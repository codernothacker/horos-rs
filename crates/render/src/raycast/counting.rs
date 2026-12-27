//! How much a ray reads, counted by the shader itself in place of its colour. A graphics card
//! hides what a sample costs, and the software adapter of Windows does not.

use super::*;
use crate::{VolumeOptions, VolumeShape};
use std::cell::Cell;
use std::ops::ControlFlow;
use viewer_types::PlaneGeometry;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Count {
    Samples,
    /// Of the volume, its mask and the bodies.
    Texels,
}

thread_local! {
    /// What the shaders that this thread makes write.
    static WANTED: Cell<Option<Count>> = const { Cell::new(None) };
    /// Whether its pictures read also what is clear.
    static ALL: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn reads_all() -> bool {
    ALL.get()
}

/// Without leaving out blocks in which nothing is seen.
fn reading_all<T>(work: impl FnOnce() -> T) -> T {
    ALL.set(true);
    let out = work();
    ALL.set(false);
    out
}

/// The same shader, or one whose pixels have a number in place of a colour.
pub(super) fn counted(mut source: String) -> String {
    let Some(what) = WANTED.get() else {
        return source;
    };
    let places: &[(&str, &str)] = match what {
        Count::Samples => &[("fn distance_of(ray: Ray, j: i32) -> f32 {", "1u")],
        Count::Texels => &[
            (
                "fn trilinear(t: texture_3d<f32>, a: vec3i, b: vec3i, f: vec3f) -> f32 {",
                "8u",
            ),
            ("fn voxel(x: i32, y: i32, z: i32) -> f32 {", "1u"),
            ("fn body_voxel(i: vec3i) -> vec4f {", "1u"),
        ],
    };
    for (place, by) in places {
        source = source.replace(place, &format!("{place}\n    counted += {by};"));
    }
    for name in ["render", "render_solids"] {
        let real = format!("fn {name}(p: vec2f) -> vec4f {{");
        let instead = format!(
            "fn {name}(p: vec2f) -> vec4f {{
                let seen = {name}_seen(p);
                // It is used, so that nothing is left out.
                return unpack4x8unorm(counted + u32(seen.a < -1.0));
            }}
            fn {name}_seen(p: vec2f) -> vec4f {{"
        );
        source = source.replace(&real, &instead);
    }
    source + "\nvar<private> counted: u32;\n"
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

fn gpu() -> Option<Gpu> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).ok()?;
    Some(Gpu { device, queue })
}

const SIDE: u32 = 96;
const SIZE: [u32; 2] = [256, 256];

/// A dense ball in the middle of nothing.
fn volume(gpu: &Gpu) -> GpuVolume {
    let shape = VolumeShape {
        dims: [SIDE; 3],
        first_slice: PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        },
        slice_step: [0.0, 0.0, 1.0],
    };
    let value = |i: u32| {
        let v = [i % SIDE, i / SIDE % SIDE, i / (SIDE * SIDE)];
        let r = v
            .map(|v| (f64::from(v) - 47.5).powi(2))
            .iter()
            .sum::<f64>()
            .sqrt();
        if r < 20.0 { 1000.0 } else { 0.0 }
    };
    let voxels: Vec<f32> = (0..SIDE.pow(3)).map(value).collect();
    let options = VolumeOptions::default();
    let go_on = |_| ControlFlow::Continue(());
    GpuVolume::from_slices(&gpu.device, &gpu.queue, &shape, options, [voxels], go_on).unwrap()
}

/// A ball of 8 mm beside it, in a box of 24 mm.
fn body(gpu: &Gpu) -> Bodies {
    let depth = |i: u32| {
        let v = [i % 24, i / 24 % 24, i / 576].map(|v| f64::from(v) - 11.5);
        let r = v.iter().map(|v| v * v).sum::<f64>().sqrt();
        [(127.5 + 50.0 * (8.0 - r)).round() as u8, 0, 0, 0]
    };
    let depth: Vec<_> = (0..24u32.pow(3)).map(depth).collect();
    let steps = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let origin = [4.0, 4.0, 4.0];
    Bodies::upload(&gpu.device, &gpu.queue, [24; 3], origin, steps, &depth).unwrap()
}

/// Clear below `from`, and from there on with this opacity.
fn look(from: f32, opacity: f32) -> RayMode {
    let point = |value, opacity| TransferPoint {
        value,
        color: [1.0, 0.8, 0.6],
        opacity,
    };
    let points = vec![point(from, 0.0), point(from, opacity)];
    RayMode::Volume(VolumeLook {
        transfer: TransferFunction::new(points).unwrap(),
        shading: Some(Shading::default()),
        background: [0.0; 3],
    })
}

fn solids(bodies: Option<&Bodies>, opacity: f32) -> Solids<'_> {
    let paint = Paint {
        color: [0.2, 0.9, 0.3],
        opacity,
    };
    Solids {
        bodies,
        paints: [paint, Paint::default(), Paint::default(), Paint::default()],
        surfaces: [None; MOST_SURFACES],
        light: Shading::default(),
        alone: false,
    }
}

/// The mean of a pixel.
fn count(gpu: &Gpu, job: &RaycastJob, what: Count) -> f64 {
    WANTED.set(Some(what));
    let caster = Arc::new(Raycaster::new(&gpu.device).unwrap());
    let target = caster.target(&gpu.device, &job.mode, SIZE).unwrap();
    caster
        .submit_job(&gpu.device, &gpu.queue, job, &target)
        .unwrap();
    WANTED.set(None);
    let bytes = crate::headless::read_texture(&gpu.device, &gpu.queue, target.texture()).unwrap();
    let all = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u64::from(u32::from_le_bytes(*b)));
    all.sum::<u64>() as f64 / f64::from(SIZE[0] * SIZE[1])
}

struct Case {
    name: &'static str,
    bodies: bool,
    alone: bool,
    opacity: f32,
    glass: bool,
}

const CASES: [Case; 7] = {
    const fn case(
        name: &'static str,
        bodies: bool,
        alone: bool,
        opacity: f32,
        glass: bool,
    ) -> Case {
        Case {
            name,
            bodies,
            alone,
            opacity,
            glass,
        }
    }
    [
        case("no body", false, false, 0.0, false),
        case("a body", true, false, 1.0, false),
        case("one that is not seen", true, false, 0.0, false),
        case("a body alone", true, true, 1.0, false),
        case("one like glass alone", true, true, 0.4, false),
        case("glass", false, false, 0.0, true),
        case("a body in glass", true, false, 0.4, true),
    ]
};

fn job<'a>(case: &Case, volume: &'a GpuVolume, bodies: &'a Bodies) -> RaycastJob<'a> {
    let camera = Camera::fit(
        volume.shape(),
        ViewFrom::Anterior,
        Projection::Orthographic,
        SIZE,
    );
    let camera = camera.orbited(0.5, 0.3).unwrap();
    let mode = match case.glass {
        true => look(-1.0, 0.004),
        false => look(500.0, 1.0),
    };
    let solids = case.bodies.then(|| Solids {
        alone: case.alone,
        ..solids(Some(bodies), case.opacity)
    });
    RaycastJob {
        solids,
        ..RaycastJob::new(volume, camera, mode, FULL)
    }
}

/// A body costs what is read of itself, and one without the volume costs nothing else.
#[test]
fn a_body_costs_only_what_is_read_of_it() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    let (volume, bodies) = (volume(&gpu), body(&gpu));
    let all = CASES.map(|case| {
        let job = job(&case, &volume, &bodies);
        let [samples, texels] =
            [Count::Samples, Count::Texels].map(|what| reading_all(|| count(&gpu, &job, what)));
        eprintln!(
            "{}: {samples:.2} samples and {texels:.1} texels in a pixel",
            case.name
        );
        [samples, texels]
    });
    let [plain, with, unseen, alone, glass_alone, glass, in_glass] = all;
    // Both ways the first one is the same picture.
    assert!(plain[0] > 40.0 && plain[1] > 8.0 * 40.0, "{plain:?}");
    assert_eq!(unseen, plain);
    // The box of the body has a 64th of the volume.
    assert!(with[1] < plain[1] * 1.1, "{with:?} {plain:?}");
    assert!(in_glass[1] < glass[1] * 1.1, "{in_glass:?} {glass:?}");
    for alone in [alone, glass_alone] {
        assert!(alone[0] < plain[0] / 10.0, "{alone:?} {plain:?}");
        assert!(alone[1] < plain[1] / 10.0, "{alone:?} {plain:?}");
    }
}

/// The light of a veil costs most of a picture. A draft saves it, and looks the same.
#[test]
fn a_draft_saves_the_light_of_a_veil() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    let (volume, bodies) = (volume(&gpu), body(&gpu));
    let [glass, solid] = [&CASES[5], &CASES[0]].map(|case| job(case, &volume, &bodies));
    let texels = |job: &RaycastJob| count(&gpu, job, Count::Texels);
    let (all, less) = (texels(&glass), texels(&job_with(&glass, true)));
    eprintln!("a veil: {all:.0} texels in a pixel, {less:.0} in a draft");
    assert!(less < all / 3.0, "{all} {less}");
    // What hides something is as before.
    assert_eq!(texels(&solid), texels(&job_with(&solid, true)));

    let [a, b] = [glass.clone(), job_with(&glass, true)].map(|job| {
        let caster = Arc::new(Raycaster::new(&gpu.device).unwrap());
        let target = caster.target(&gpu.device, &job.mode, SIZE).unwrap();
        caster
            .submit_job(&gpu.device, &gpu.queue, &job, &target)
            .unwrap();
        crate::headless::read_texture(&gpu.device, &gpu.queue, target.texture()).unwrap()
    });
    let most = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max();
    eprintln!("they differ by {most:?} of 255 at most");
    assert!(most < Some(8), "{most:?}");
    assert!(a.iter().any(|v| (30..250).contains(v)), "there is no veil");
}

fn job_with<'a>(job: &RaycastJob<'a>, draft: bool) -> RaycastJob<'a> {
    RaycastJob {
        draft,
        ..job.clone()
    }
}

/// Whatever is in the volume: with and without it, the same bytes.
#[test]
fn leaving_out_what_is_clear_changes_no_picture() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    let dims = [45, 38, 59];
    let shape = VolumeShape {
        dims,
        first_slice: PlaneGeometry {
            origin: [-20.0, -30.0, 5.0],
            row_dir: [0.8, 0.6, 0.0],
            col_dir: [-0.6, 0.8, 0.0],
            col_spacing: 0.7,
            row_spacing: 0.9,
        },
        slice_step: [0.0, 0.2, 1.3],
    };
    // Four balls of different size and strength, two of them at the edge.
    let balls = [
        ([9.0, 10.0, 12.0], 6.0, 900.0),
        ([30.0, 25.0, 30.0], 3.0, 400.0),
        ([44.0, 5.0, 50.0], 8.0, 700.0),
        ([22.0, 37.0, 0.0], 5.0, 300.0),
    ];
    let value = |i: u32| {
        let v = [i % 45, i / 45 % 38, i / (45 * 38)].map(f64::from);
        let of = |(center, radius, peak): &([f64; 3], f64, f64)| {
            let d = minus(v, *center);
            peak * (1.0 - dot(d, d).sqrt() / (2.0 * radius)).max(0.0)
        };
        balls.iter().map(of).sum::<f64>() as f32
    };
    let voxels: Vec<f32> = (0..dims.iter().product()).map(value).collect();
    let upload = |max_axis, format| {
        let options = VolumeOptions {
            max_axis,
            format,
            ..Default::default()
        };
        let go_on = |_| ControlFlow::Continue(());
        GpuVolume::from_slices(&gpu.device, &gpu.queue, &shape, options, [&voxels], go_on).unwrap()
    };
    let volumes = [
        upload(None, ScalarFormat::R32Float),
        upload(Some(30), ScalarFormat::R16Float),
    ];
    let shown = |i: usize, _: f32| i % 45 > 12;
    let whole = Volume {
        dims,
        first_slice: shape.first_slice,
        slice_step: shape.slice_step,
        voxels: voxels.clone().into(),
    };
    let mask = VolumeMask::from_volume(&gpu.device, &gpu.queue, &whole, shown).unwrap();
    let body = body(&gpu);
    let size = [96, 80];
    let caster = Raycaster::new(&gpu.device).unwrap();
    let mut different = 0;
    for volume in &volumes {
        for (view, turn) in [
            (ViewFrom::Anterior, 0.0),
            (ViewFrom::Left, 0.4),
            (ViewFrom::Head, 1.1),
        ] {
            for (from, opacity) in [(-1.0, 0.01), (150.0, 0.05), (420.0, 1.0), (5000.0, 1.0)] {
                for extra in 0..9 {
                    let projection = match extra {
                        1 => Projection::Perspective { distance: 90.0 },
                        _ => Projection::Orthographic,
                    };
                    let camera = Camera::fit(&shape, view, projection, size);
                    let camera = camera.orbited(turn, turn / 3.0).unwrap();
                    let mut job = RaycastJob::new(volume, camera, look(from, opacity), FULL);
                    let quality = FULL;
                    match extra {
                        2 => job.mask = Some(&mask),
                        3 => {
                            let mut cut = CropBox::whole(&shape);
                            cut.half_axes = cut.half_axes.map(|a| a.map(|v| v * 0.6));
                            job.crop = Some(cut);
                        }
                        4 => {
                            let RayMode::Volume(look) = look(250.0, 0.1) else {
                                unreachable!()
                            };
                            let volume = &volumes[0];
                            let transfer = look.transfer;
                            job = job.with_top(Top { volume, transfer }, quality);
                        }
                        5 => job.solids = Some(solids(Some(&body), 0.5)),
                        6..9 => {
                            job.mask = (extra == 8).then_some(&mask);
                            job.mode = RayMode::Projection {
                                mode: match extra {
                                    7 => SlabMode::Min,
                                    _ => SlabMode::Max,
                                },
                                outside: -1000.0,
                            }
                        }
                        _ => {}
                    }
                    let picture = || {
                        let target = caster.target(&gpu.device, &job.mode, size).unwrap();
                        caster
                            .submit_job(&gpu.device, &gpu.queue, &job, &target)
                            .unwrap();
                        let texture = target.texture();
                        let bytes = crate::headless::read_texture(&gpu.device, &gpu.queue, texture);
                        let pixels = [[48.0, 40.0], [30.0, 20.0], [61.0, 55.0]];
                        let picks = pixels.map(|pixel| {
                            let (device, queue) = (&gpu.device, &gpu.queue);
                            caster.pick(device, queue, &job, size, pixel).unwrap()
                        });
                        (bytes.unwrap(), picks)
                    };
                    let (some, all) = (picture(), reading_all(picture));
                    let what = format!("{view:?} from {from} with {opacity}, {extra}");
                    assert!(some.0 == all.0, "the picture: {what}");
                    assert_eq!(some.1, all.1, "{what}");
                    different += usize::from(some.0.iter().any(|v| ![0, 255].contains(v)));
                }
            }
        }
    }
    assert!(different > 60, "only {different} pictures show something");
}

/// A ball in the middle of nothing costs little more than the ball.
#[test]
fn what_is_clear_costs_nothing() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    let (volume, bodies) = (volume(&gpu), body(&gpu));
    for i in [0, 1] {
        let job = job(&CASES[i], &volume, &bodies);
        let texels = || count(&gpu, &job, Count::Texels);
        let (some, all) = (texels(), reading_all(texels));
        eprintln!("{}: {some:.0} texels in place of {all:.0}", CASES[i].name);
        assert!(some < all / 3.0, "{some} {all}");
    }
}

/// It would hold up the next draft.
#[test]
fn a_draft_never_begins_another_trial() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    let (volume, bodies) = (volume(&gpu), body(&gpu));
    let caster = Raycaster::new(&gpu.device).unwrap();
    let full = job(&CASES[0], &volume, &bodies);
    let target = caster.target(&gpu.device, &full.mode, SIZE).unwrap();
    let again = |job: &RaycastJob| {
        let places = Places::for_job(job, Kind::Render).unwrap();
        let volumes = (&volume, None);
        let made = caster
            .made(&gpu.device, &gpu.queue, Kind::Render, volumes, places)
            .unwrap();
        // As if the first trial had been a slow one.
        lock(&made.limit).pass_samples = 1000;
        let passes = caster.start(&gpu.device, &gpu.queue, job, &target).unwrap();
        passes.retrial.is_some()
    };
    assert!(again(&full));
    assert!(!again(&job_with(&full, true)));
}

/// The same pictures on this adapter.
#[test]
#[ignore = "prints times; run alone"]
fn what_bodies_cost() {
    let gpu = gpu().unwrap();
    let (volume, bodies) = (volume(&gpu), body(&gpu));
    let caster = Arc::new(Raycaster::new(&gpu.device).unwrap());
    for case in &CASES {
        let job = job(case, &volume, &bodies);
        let size = [1536, 1536];
        let target = caster.target(&gpu.device, &job.mode, size).unwrap();
        let mut times: Vec<f64> = (0..9)
            .map(|_| {
                let started = Instant::now();
                caster
                    .submit_job(&gpu.device, &gpu.queue, &job, &target)
                    .unwrap();
                wait(&gpu.device, None).unwrap();
                started.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        eprintln!("{}: {:.1} ms, at best {:.1}", case.name, times[4], times[0]);
    }
}

/// What is counted before a picture is what the shader then reads, also after another curve or
/// crop box. If not, the speed that one picture teaches is wrong for the next one.
#[test]
fn the_effort_known_before_is_what_is_read() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    let volume = volume(&gpu);
    let camera = Camera::fit(
        volume.shape(),
        ViewFrom::Anterior,
        Projection::Orthographic,
        SIZE,
    );
    let camera = camera.orbited(0.5, 0.3).unwrap();
    // A veil, so that no ray ends early.
    let of = |from, part: f64| {
        let mut job = RaycastJob::new(&volume, camera, look(from, 0.004), FULL);
        if part < 1.0 {
            let mut cut = CropBox::whole(volume.shape());
            cut.half_axes = cut.half_axes.map(|a| a.map(|v| v * part));
            job.crop = Some(cut);
        }
        let effort = job.effort().unwrap();
        let known = job.samples(SIZE, &effort) as f64 / f64::from(SIZE[0] * SIZE[1]);
        let read = count(&gpu, &job, Count::Texels);
        (known, read)
    };
    let (known, read) = of(-1.0, 1.0);
    for (from, part) in [(500.0, 1.0), (-1.0, 0.6), (500.0, 0.6), (-1.0, 0.3)] {
        let now = of(from, part);
        let [by, really] = [now.0 / known, now.1 / read];
        eprintln!("from {from}, {part} of it: {by:.3} of the first is known, {really:.3} read");
        assert!(really < 0.7, "it is another picture: {really}");
        // Never far too little, which would make a draft too large.
        assert!(
            by > really / 1.5 && by < really * 3.0 + 0.1,
            "{by} {really}"
        );
    }
}

/// A frame that has room for less than a row waits only for one that is handed out as a whole.
#[test]
fn a_row_that_needs_several_submissions_is_known() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    let (volume, bodies) = (volume(&gpu), body(&gpu));
    let caster = Raycaster::new(&gpu.device).unwrap();
    let job = job(&CASES[0], &volume, &bodies);
    let target = caster.target(&gpu.device, &job.mode, SIZE).unwrap();
    let mut found = Vec::new();
    for most in [1000, 1 << 12, 1 << 16, 1 << 20, 1 << 24] {
        let (device, queue) = (&gpu.device, &gpu.queue);
        let mut passes = caster.start(device, queue, &job, &target).unwrap();
        // As if the adapter was fast.
        passes.part = 1 << 24;
        let row = passes.next_row(most);
        passes.submit_part(device, queue, u64::MAX, most).unwrap();
        assert_eq!(row.is_some(), passes.progress().0 >= SIZE[0] as usize);
        found.push(row.is_some());
    }
    assert!(!found[0] && found[4], "{found:?}");
}

/// The limit of a submission is counted with the longest way that is possible, whatever the rays
/// that are followed have found.
#[test]
fn no_ray_is_longer_than_the_longest() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    let volume = volume(&gpu);
    let size = [240, 200];
    for distance in [None, Some(60.0), Some(200.0)] {
        for turn in [0.0, 0.4, 0.8, 1.3] {
            for flat in [1.0, 0.1] {
                let projection = match distance {
                    Some(distance) => Projection::Perspective { distance },
                    None => Projection::Orthographic,
                };
                let camera = Camera::fit(volume.shape(), ViewFrom::Left, projection, size);
                let camera = camera.orbited(turn, turn / 2.0).unwrap();
                let mut job = RaycastJob::new(&volume, camera, look(-1.0, 0.004), FULL);
                let mut cut = CropBox::whole(volume.shape());
                cut.half_axes[0] = cut.half_axes[0].map(|v| v * flat);
                job.crop = Some(cut);
                let most = job.effort().unwrap().longest_way() * job.longest();
                let longest = effort::longest_of(&job, size);
                let what = format!("{distance:?}, turned {turn}, {flat}");
                assert!(longest > 0.0 && longest <= most, "{what}: {longest} {most}");
            }
        }
    }
}
