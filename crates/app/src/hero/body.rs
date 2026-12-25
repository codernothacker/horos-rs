//! From a series to a picture of the body in 3D, without a window.
//!
//! The picture is a preview: every n-th slice when there are many, a light blur against noise,
//! and a fixed direction. It holds at most [`VOXELS`] voxels, which is 256 MiB of main memory
//! and half of that on the graphics device, and nothing of it stays when the picture is made.

use super::Stop;
use super::bones::{self, Grid};
use crate::volume3d::eye::letters;
use dicom_dictionary_std::tags;
use eframe::wgpu;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use viewer_dicom_core::DicomFile;
use viewer_engine::{DicomSource, EdgeLabels, PixelUnit};
use viewer_library::{SeriesRow, Thumbnail};
use viewer_mpr::{BuildError, BuildOptions, Frames, Selection, SourceFrames, Spacing, StackPlan};
use viewer_render::{
    Camera, FULL, GpuVolume, Projection, Quality, RayMode, RaycastJob, Raycaster, RenderError,
    ScalarFormat, Shading, TransferFunction, TransferPoint, ViewFrom, VolumeOptions, VolumeShape,
    headless,
};
use viewer_types::{FrameRef, PlaneGeometry, Vec3, Volume, dot};

/// In pixels.
pub const SIZE: [u32; 2] = [1000, 900];
/// More slices than this are thinned out.
pub const VOXELS: usize = 64 << 20;
/// With fewer slices a body has steps.
pub const FEWEST: usize = 40;
/// Millimetres between two slices, at most.
const COARSEST: f64 = 5.0;
/// Millimetres from the first slice to the last, at least.
const SHORTEST: f64 = 80.0;
/// Work for the graphics device at a time, so that the window goes on being drawn.
const PIECE: u64 = 4 << 20;
/// So far from 0 something is seen.
const SEEN: f32 = 120.0;
/// How far the body is turned, in radians, to the side and forwards.
const TURNED: [f64; 2] = [0.42, 0.10];

/// Why there is no picture.
pub enum Trouble {
    /// These images make none, however often one tries.
    Never,
    /// Perhaps another time: stopped, a file in use, no memory.
    Now,
}

impl From<RenderError> for Trouble {
    fn from(_: RenderError) -> Self {
        Self::Now
    }
}

/// The graphics device, and the shaders once they are made.
#[derive(Clone)]
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    caster: Arc<std::sync::OnceLock<Raycaster>>,
}

impl Gpu {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Self {
            device,
            queue,
            caster: Arc::default(),
        }
    }

    fn caster(&self) -> Result<&Raycaster, RenderError> {
        if self.caster.get().is_none() {
            let made = Raycaster::new(&self.device)?.with_pass_limit(PIECE);
            let _ = self.caster.set(made);
        }
        self.caster.get().ok_or(RenderError::DeviceLost)
    }
}

/// Series that are worth trying, the best one first. Only the headers decide in the end.
pub fn candidates(series: &[SeriesRow]) -> Vec<&SeriesRow> {
    let mut found: Vec<(i64, &SeriesRow)> = series
        .iter()
        .filter(|s| s.modality == "CT" && s.frame_count as usize >= FEWEST)
        .map(|s| (worth(s), s))
        .filter(|(worth, _)| *worth > 0)
        .collect();
    // Among equals the first one, as in the list.
    found.sort_by_key(|(worth, _)| -worth);
    found.into_iter().map(|(_, s)| s).take(3).collect()
}

fn worth(series: &SeriesRow) -> i64 {
    let name = series.description.to_lowercase();
    let both = format!("{name} {}", series.protocol.to_lowercase());
    let says = |words: &[&str]| words.iter().any(|w| both.contains(w));
    let mut worth = 1000 + i64::from(series.frame_count.min(400));
    // Pictures made from others, and overviews.
    // The protocol names what is made in the whole examination.
    let others = [
        "scout",
        "topogram",
        "localizer",
        "surview",
        "mip",
        "dose",
        "3d",
        "vrt",
    ];
    if others.iter().any(|w| name.contains(w)) {
        return 0;
    }
    if says(&["contrast", "angio", "cta", "arter", "ven", "portal", "c+"]) {
        worth += 300;
    }
    // Made for edges, which is mostly noise in 3D.
    if says(&["lung", "bone", "sharp", "pulmo", "knochen", "lunge", "hr"]) {
        worth -= 350;
    }
    if says(&["cor", "sag"]) {
        worth -= 200;
    }
    worth
}

/// What is ready to be drawn.
pub struct Model {
    volume: Volume,
    /// Vessels with contrast medium are shown as well, below 0, see [`bones`].
    #[cfg(test)]
    pub vessels: bool,
}

/// Reads the slices. One thread, so that the rest of the program goes first.
pub fn read(frames: Vec<FrameRef>, stop: &Stop) -> Result<Model, Trouble> {
    read_at_most(frames, VOXELS, stop)
}

fn read_at_most(frames: Vec<FrameRef>, voxels: usize, stop: &Stop) -> Result<Model, Trouble> {
    let first = frames.first().ok_or(Trouble::Never)?.path.clone();
    let source: Arc<dyn Frames> =
        Arc::new(SourceFrames::new(Arc::new(DicomSource::default()), frames));
    let headers = (0..source.len())
        .map(|i| source.header(i, &stop.0))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Trouble::Now)?;
    if headers.iter().any(|h| h.unit != PixelUnit::Hounsfield) {
        return Err(Trouble::Never);
    }
    let all: Vec<usize> = (0..headers.len()).collect();
    let whole = BuildOptions {
        max_bytes: u64::MAX,
        ..Default::default()
    };
    let plan = StackPlan::new(&headers, &all, &whole).map_err(|_| Trouble::Never)?;
    let grid = plan.grid();
    let step = dot(grid.slice_step(), grid.slice_step()).sqrt();
    let [columns, rows, slices] = grid.dims().map(|n| n as usize);
    let far = step * slices as f64;
    if *plan.spacing() != Spacing::Even || slices < FEWEST || step > COARSEST || far < SHORTEST {
        return Err(Trouble::Never);
    }
    let area = (columns * rows).max(1);
    let every = (slices * area).div_ceil(voxels).max(1);
    if slices / every < FEWEST {
        return Err(Trouble::Never);
    }
    let chosen: Vec<usize> = plan.order().iter().copied().step_by(every).collect();
    let contrast = has_contrast(&first);
    let options = BuildOptions {
        // Two more slices are held while it is built.
        max_bytes: ((voxels + 3 * area) * 4) as u64,
        ..Default::default()
    };
    let chosen = Selection::new(source, chosen);
    let built = viewer_mpr::build_volume(&chosen, &options, &stop.0, &mut |_| {});
    let built = built.map_err(|e| match e {
        BuildError::Cancelled | BuildError::OutOfMemory { .. } | BuildError::Frame { .. } => {
            Trouble::Now
        }
        _ => Trouble::Never,
    })?;
    let mut volume = built.volume().clone();
    drop(built);
    // Nobody else holds it now, so nothing is copied.
    let values = Arc::get_mut(&mut volume.voxels).ok_or(Trouble::Now)?;
    let length = |v: Vec3| dot(v, v).sqrt();
    let grid = Grid {
        dims: volume.dims.map(|n| n as usize),
        step: [
            volume.first_slice.col_spacing,
            volume.first_slice.row_spacing,
            length(volume.slice_step),
        ],
    };
    bones::cut_free(values, grid, stop)?;
    smooth(values, grid.dims, stop)?;
    // Some say that there was contrast medium for images from before it was given.
    let level = bones::vessels(values, grid).filter(|_| contrast);
    bones::separate(values, grid, level, stop)?;
    let volume = crop(volume)?;
    Ok(Model {
        volume,
        #[cfg(test)]
        vessels: level.is_some(),
    })
}

/// Whether the images say that they were made with contrast medium.
fn has_contrast(path: &std::path::Path) -> bool {
    let Ok(file) = DicomFile::open(path) else {
        return false;
    };
    let agent = file.data_set().element(tags::CONTRAST_BOLUS_AGENT).ok();
    let agent = agent.and_then(|e| e.to_str().ok().map(|s| s.trim().to_lowercase()));
    agent.is_some_and(|a| !["", "no", "none", "n", "without"].contains(&a.as_str()))
}

/// The mean with both neighbours along each axis, in place. Values that a half float cannot
/// hold exactly are of metal and of nothing.
fn smooth(values: &mut [f32], [w, h, d]: [usize; 3], stop: &Stop) -> Result<(), Trouble> {
    for (stride, count) in [(1, w), (w, h), (w * h, d)] {
        if count < 3 {
            continue;
        }
        let block = stride * count;
        for lines in values.chunks_exact_mut(block) {
            stop.check()?;
            // The row before, as it was.
            let mut before = lines[..stride].to_vec();
            for i in 0..count {
                for (k, before) in before.iter_mut().enumerate() {
                    let at = i * stride + k;
                    let here = lines[at];
                    let next = if i + 1 < count {
                        lines[at + stride]
                    } else {
                        here
                    };
                    lines[at] = (*before + 2.0 * here + next) / 4.0;
                    *before = here;
                }
            }
        }
    }
    values
        .iter_mut()
        .for_each(|v| *v = v.clamp(-1024.0, 2047.0));
    Ok(())
}

/// Only the part in which there is something: that is less to draw.
fn crop(volume: Volume) -> Result<Volume, Trouble> {
    let [w, h, d] = volume.dims.map(|n| n as usize);
    let mut from = [w, h, d];
    let mut to = [0; 3];
    for (n, row) in volume.voxels.chunks_exact(w).enumerate() {
        let Some(first) = row.iter().position(|v| *v != 0.0) else {
            continue;
        };
        let last = row.iter().rposition(|v| *v != 0.0).unwrap_or(first);
        for (axis, [a, b]) in [[first, last], [n % h; 2], [n / h; 2]]
            .into_iter()
            .enumerate()
        {
            from[axis] = from[axis].min(a);
            to[axis] = to[axis].max(b + 1);
        }
    }
    if from[0] >= to[0] {
        return Err(Trouble::Never);
    }
    // A slope needs its neighbours.
    let from = from.map(|n| n.saturating_sub(2));
    let to: [usize; 3] = std::array::from_fn(|i| (to[i] + 2).min([w, h, d][i]));
    let size: [usize; 3] = std::array::from_fn(|i| to[i] - from[i]);
    if size.iter().product::<usize>() * 10 > w * h * d * 9 {
        return Ok(volume);
    }
    let mut voxels = Vec::new();
    if voxels.try_reserve_exact(size.iter().product()).is_err() {
        return Err(Trouble::Now);
    }
    for z in from[2]..to[2] {
        for y in from[1]..to[1] {
            voxels.extend_from_slice(&volume.voxels[(z * h + y) * w..][from[0]..to[0]]);
        }
    }
    let corner = volume
        .first_slice
        .pixel_to_patient(from[0] as f64, from[1] as f64);
    let step = volume.slice_step;
    Ok(Volume {
        dims: size.map(|n| n as u32),
        voxels: voxels.into(),
        first_slice: PlaneGeometry {
            origin: std::array::from_fn(|i| corner[i] + step[i] * from[2] as f64),
            ..volume.first_slice
        },
        slice_step: step,
    })
}

/// Turned a little to the side, with all that can be seen in the picture.
fn camera(volume: &Volume) -> Result<Camera, Trouble> {
    let shape = VolumeShape::from(volume);
    let from = Camera::fit(&shape, ViewFrom::Anterior, Projection::Orthographic, SIZE)
        .orbited(TURNED[0], TURNED[1])?;
    let [right, down, _] = from.axes()?;
    let [w, h, d] = volume.dims.map(|n| n as usize);
    // Where bright things are. Single dots are noise, so a few of them on each side do not
    // count.
    let mut places: [Vec<f32>; 2] = Default::default();
    let first: PlaneGeometry = volume.first_slice;
    for z in (0..d).step_by(2) {
        for y in (0..h).step_by(4) {
            let row = &volume.voxels[(z * h + y) * w..][..w];
            for x in (0..w).step_by(4).filter(|x| row[*x].abs() >= SEEN) {
                let p = first.pixel_to_patient(x as f64, y as f64);
                let p: Vec3 =
                    std::array::from_fn(|i| p[i] + volume.slice_step[i] * z as f64 - from.focus[i]);
                places[0].push(dot(p, right) as f32);
                places[1].push(dot(p, down) as f32);
            }
        }
    }
    // Nothing would be seen.
    if places[0].len() < 200 {
        return Err(Trouble::Never);
    }
    let ends = places.map(|mut p| {
        p.sort_unstable_by(f32::total_cmp);
        let out = p.len() / 1000;
        [p[out], p[p.len() - 1 - out]].map(f64::from)
    });
    let middle = ends.map(|[a, b]| (a + b) / 2.0);
    let need = ends.map(|[a, b]| (b - a) * 1.04 + 4.0);
    let mm = (need[0] / f64::from(SIZE[0])).max(need[1] / f64::from(SIZE[1]));
    Ok(Camera {
        focus: std::array::from_fn(|i| from.focus[i] + right[i] * middle[0] + down[i] * middle[1]),
        field: SIZE.map(|n| f64::from(n) * mm),
        ..from
    })
}

/// The letters at the sides of every picture of this kind: the direction never changes.
pub fn sides() -> EdgeLabels {
    let shape = VolumeShape {
        dims: [2, 2, 2],
        first_slice: PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        },
        slice_step: [0.0, 0.0, 1.0],
    };
    Camera::fit(&shape, ViewFrom::Anterior, Projection::Orthographic, SIZE)
        .orbited(TURNED[0], TURNED[1])
        .and_then(|c| letters(&c))
        .unwrap_or_default()
}

/// Ivory for bone above 0 and red for vessels below, see [`bones`].
fn bone_and_vessels() -> Result<TransferFunction, RenderError> {
    let point = |value, color, opacity| TransferPoint {
        value,
        color,
        opacity,
    };
    TransferFunction::new(vec![
        point(-900.0, [0.98, 0.46, 0.34], 0.9),
        point(-250.0, [0.90, 0.26, 0.19], 0.55),
        point(-90.0, [0.72, 0.12, 0.09], 0.22),
        point(-20.0, [0.45, 0.04, 0.04], 0.0),
        point(50.0, [0.76, 0.62, 0.46], 0.0),
        point(160.0, [0.90, 0.78, 0.62], 0.20),
        point(400.0, [0.99, 0.91, 0.77], 0.65),
        point(1300.0, [1.0, 0.98, 0.91], 0.95),
    ])
}

/// Draws it on nothing: the colours are multiplied with the opacity already.
pub fn draw(model: Model, gpu: &Gpu, stop: &Stop) -> Result<Thumbnail, Trouble> {
    let camera = camera(&model.volume)?;
    let look = viewer_render::VolumeLook {
        transfer: bone_and_vessels()?,
        shading: Some(Shading {
            ambient: 0.34,
            ..Default::default()
        }),
        background: [0.0; 3],
    };
    let volume = {
        let shape = VolumeShape::from(&model.volume);
        let area = (shape.dims[0] * shape.dims[1]) as usize;
        let options = VolumeOptions {
            format: ScalarFormat::R16Float,
            ..Default::default()
        };
        let pieces = model.volume.voxels.chunks(area * 8);
        let (device, queue) = (&gpu.device, &gpu.queue);
        GpuVolume::from_slices(device, queue, &shape, options, pieces, |_| {
            match stop.0.is_cancelled() {
                true => std::ops::ControlFlow::Break(()),
                false => std::ops::ControlFlow::Continue(()),
            }
        })?
    };
    drop(model);
    let caster = gpu.caster()?;
    // On black and on white: the difference is what can be seen through it.
    let mut pictures = [0.0, 1.0].into_iter().map(|background| {
        let mode = RayMode::Volume(viewer_render::VolumeLook {
            background: [background; 3],
            ..look.clone()
        });
        // Between a draft and the picture of a 3D window, which nobody could tell apart here.
        let quality = Quality { gap: 1.0, ..FULL };
        let job = RaycastJob::new(&volume, camera, mode.clone(), quality);
        let target = caster.target(&gpu.device, &mode, SIZE)?;
        let mut passes = caster.start(&gpu.device, &gpu.queue, &job, &target)?;
        loop {
            stop.check()?;
            if passes.submit_next(&gpu.device, &gpu.queue)?.is_none() {
                break;
            }
            finish(gpu)?;
        }
        Ok(headless::read_texture(
            &gpu.device,
            &gpu.queue,
            target.texture(),
        )?)
    });
    let mut next = || pictures.next().unwrap_or(Err(Trouble::Now));
    let (black, white) = (next()?, next()?);
    Ok(Thumbnail {
        width: SIZE[0],
        height: SIZE[1],
        rgba: cut_out(&black, &white),
    })
}

/// Waits until the device has done its work, without keeping others from it.
fn finish(gpu: &Gpu) -> Result<(), Trouble> {
    let done = Arc::new(AtomicBool::new(false));
    let here = Arc::clone(&done);
    gpu.queue
        .on_submitted_work_done(move || here.store(true, Ordering::Release));
    for _ in 0..10_000 {
        if gpu.device.poll(wgpu::PollType::Poll).is_err() {
            return Err(Trouble::Now);
        }
        if done.load(Ordering::Acquire) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Err(Trouble::Now)
}

fn cut_out(black: &[u8], white: &[u8]) -> Vec<u8> {
    let pixels = black
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white.as_chunks::<4>().0);
    let mut out = Vec::with_capacity(black.len());
    for (b, w) in pixels {
        let through = (0..3).map(|i| w[i].saturating_sub(b[i])).max();
        let opacity = 255 - through.unwrap_or(0);
        out.extend((0..3).map(|i| b[i].min(opacity)));
        out.push(opacity);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::make_test_data::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT};
    use viewer_library::{SeriesId, StudyId};

    fn row(id: i64, modality: &str, description: &str, frames: u32) -> SeriesRow {
        SeriesRow {
            id: SeriesId(id),
            study: StudyId(1),
            merged_from: None,
            series_instance_uids: Vec::new(),
            split_label: String::new(),
            series_number: None,
            modality: modality.into(),
            description: description.into(),
            protocol: String::new(),
            date: String::new(),
            time: String::new(),
            comment: String::new(),
            image_count: frames,
            frame_count: frames,
            key_image_count: 0,
            representative: None,
        }
    }

    #[test]
    fn soft_series_with_contrast_go_first() {
        let all = [
            row(1, "CT", "Topogram", 60),
            row(2, "CT", "Lung 1 mm", 400),
            row(3, "CT", "Soft tissue 5 mm", 45),
            row(4, "CT", "Soft tissue, contrast", 200),
            row(5, "MR", "T1 with contrast", 200),
            row(6, "PT", "Body", 200),
            row(7, "CT", "Soft tissue", 39),
        ];
        let ids: Vec<i64> = candidates(&all).iter().map(|s| s.id.0).collect();
        assert_eq!(ids, [4, 2, 3]);
        assert!(candidates(&all[4..]).is_empty());
    }

    /// A box with a bright bar, slice by slice at these places.
    fn files(folder: &std::path::Path, places: &[f64], agent: &str) -> Vec<FrameRef> {
        let slice = |(i, z): (usize, &f64)| {
            let mut c = Canvas::new(64, 48, -1000.0);
            c.square(20, 10, 24, 800.0);
            let dicom = Dicom::new(1, 1, i as u32 + 1, CT_CLASS, "CT", "Box")
                .plane([0.0, 0.0, *z], "1\\0\\0\\0\\1\\0", [2.0, 2.0], 2.0)
                .set(0x0018, 0x0010, "LO", agent)
                .signed(&c, -1024.0, 1.0);
            let path = folder.join(format!("{i}.dcm"));
            std::fs::write(&path, dicom.bytes(EXPLICIT)).unwrap();
            FrameRef { path, frame: 0 }
        };
        places.iter().enumerate().map(slice).collect()
    }

    fn even(count: usize) -> Vec<f64> {
        (0..count).map(|i| i as f64 * 2.0).collect()
    }

    #[test]
    fn only_even_stacks_with_enough_slices_are_read() {
        let folder = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let tried =
            |places: &[f64], voxels| read_at_most(files(folder.path(), places, ""), voxels, &stop);
        let area = 64 * 48;
        let model = tried(&even(90), VOXELS).ok().unwrap();
        assert_eq!((model.volume.dims, model.vessels), ([28, 28, 90], false));
        // The limit thins them out, and what is left is as far apart as it says.
        let model = tried(&even(90), area * 60).ok().unwrap();
        assert_eq!(model.volume.dims, [28, 28, 45]);
        assert_eq!(model.volume.slice_step, [0.0, 0.0, 4.0]);
        let never = |places: &[f64], voxels| matches!(tried(places, voxels), Err(Trouble::Never));
        assert!(never(&even(90), area * 30));
        assert!(never(&even(39), VOXELS));
        let mut gap = even(90);
        gap[60..].iter_mut().for_each(|z| *z += 6.0);
        assert!(never(&gap, VOXELS));
        let far: Vec<f64> = even(50).iter().map(|z| z * 3.0).collect();
        assert!(never(&far, VOXELS));
        // Too short for a body.
        let near: Vec<f64> = even(60).iter().map(|z| z / 2.0).collect();
        assert!(never(&near, VOXELS));

        let mut missing = files(folder.path(), &even(90), "Iodine");
        assert!(read(missing.clone(), &stop).ok().unwrap().vessels);
        missing[50].path = folder.path().join("gone.dcm");
        assert!(matches!(read(missing.clone(), &stop), Err(Trouble::Now)));
        stop.0.cancel();
        assert!(matches!(tried(&even(90), VOXELS), Err(Trouble::Now)));
    }

    #[test]
    fn noise_is_smoothed_and_even_values_stay() {
        let mut values = vec![7.0f32; 5 * 4 * 3];
        smooth(&mut values, [5, 4, 3], &Stop::default())
            .ok()
            .unwrap();
        assert!(values.iter().all(|v| *v == 7.0));
        let mut dot = vec![0.0f32; 27];
        dot[13] = 64.0;
        smooth(&mut dot, [3, 3, 3], &Stop::default()).ok().unwrap();
        assert_eq!((dot[13], dot[12], dot[9], dot[0]), (8.0, 4.0, 2.0, 1.0));
    }

    #[test]
    fn what_can_be_seen_through_is_transparent() {
        let black = [0, 0, 0, 255, 100, 50, 0, 255, 200, 200, 200, 255];
        let white = [255, 255, 255, 255, 200, 150, 100, 255, 200, 200, 200, 255];
        let out = cut_out(&black, &white);
        assert_eq!(out, [0, 0, 0, 0, 100, 50, 0, 155, 200, 200, 200, 255]);
    }
}
