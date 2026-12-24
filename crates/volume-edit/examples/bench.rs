//! Time and peak memory of every step on a made-up CT, and what it costs to bring the mask to
//! the graphics card.
//!
//! usage: bench [slices, 600 by default]

use std::alloc::{GlobalAlloc, Layout, System};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use viewer_render::{Camera, Projection, VolumeMask, wgpu};
use viewer_types::{PlaneGeometry, Volume};
use viewer_volume_edit::grow::Criterion;
use viewer_volume_edit::*;

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: passes everything on to the system allocator and only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(now, Relaxed);
        // SAFETY: same contract as ours.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        // SAFETY: same contract as ours.
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn timed<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    let start = Instant::now();
    let result = f();
    println!(
        "{name}: {:.0} ms, {:.1} MiB more at most",
        start.elapsed().as_secs_f64() * 1e3,
        (PEAK.load(Relaxed) - before) as f64 / f64::from(1 << 20)
    );
    result
}

/// Soft tissue with noise, a spine with ribs, and a vessel with contrast 4 voxels before it.
fn phantom(slices: u32) -> Volume {
    let mut seed = 1u32;
    let mut voxels = Vec::with_capacity(512 * 512 * slices as usize);
    for z in 0..slices {
        for y in 0..512 {
            for x in 0..512 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 16) as f32 / 65536.0 * 80.0 - 40.0;
                let [dx, dy] = [f64::from(x) - 256.0, f64::from(y) - 256.0];
                let skin = (dx / 230.0).hypot(dy / 170.0);
                let spine = dx.hypot(dy - 110.0) < 30.0;
                let rib = (0.88..0.95).contains(&skin) && z % 50 < 14 || {
                    // Joins them to the spine.
                    dx.abs() < 8.0 && (110.0..160.0).contains(&dy) && z % 50 < 14
                };
                let vessel = dx.hypot(dy - 61.0) < 15.0;
                voxels.push(
                    noise
                        + match (skin < 1.0, spine || rib, vessel) {
                            (false, ..) => -1000.0,
                            (_, true, _) => 700.0,
                            (.., true) => 350.0,
                            _ => 40.0,
                        },
                );
            }
        }
    }
    Volume {
        dims: [512, 512, slices],
        voxels: voxels.into(),
        first_slice: PlaneGeometry {
            origin: [-179.0, -179.0, 0.0],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.7,
            row_spacing: 0.7,
        },
        slice_step: [0.0, 0.0, 1.0],
    }
}

/// A freehand outline of 400 points over a third of the picture.
fn freehand(size: [u32; 2]) -> Vec<[f64; 2]> {
    let [w, h] = size.map(f64::from);
    (0..400)
        .map(|i| {
            let a = f64::from(i) / 400.0 * std::f64::consts::TAU;
            let r = 0.33 * h * (1.0 + 0.1 * (9.0 * a).sin());
            [w / 2.0 + r * a.cos(), h / 2.0 + r * a.sin()]
        })
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let slices = match std::env::args().nth(1) {
        Some(n) => n.parse()?,
        None => 600,
    };
    let volume = phantom(slices);
    println!(
        "512 x 512 x {slices}, {} MiB of voxels, {} threads",
        volume.voxels.len() >> 18,
        std::thread::available_parallelism()?
    );
    let mut go = |_| ControlFlow::Continue(());
    let mut edit = timed("new", || VolumeEdit::new(&volume, 256 << 20))?;

    let size = [1200, 900];
    let outline = freehand(size);
    let middle = f64::from(slices) / 2.0;
    for (name, projection) in [
        ("parallel", Projection::Orthographic),
        ("perspective", Projection::Perspective { distance: 900.0 }),
    ] {
        let camera = Camera {
            focus: [0.0, 0.0, middle],
            direction: [0.4, 1.0, -0.2],
            up: [0.0, 0.0, 1.0],
            field: [800.0, 600.0],
            projection,
        };
        let mut scissor = Scissor {
            view: View {
                focus: camera.focus,
                axes: camera.axes()?,
                field: camera.field,
                size,
                eye: match projection {
                    Projection::Orthographic => None,
                    Projection::Perspective { distance } => Some(distance),
                },
            },
            outline: &outline,
            cut: Cut::RemoveOutside,
            deepest: None,
        };
        let _ = timed(&format!("remove outside, {name}"), || {
            edit.cut(&scissor, &mut go)
        })?;
        scissor.cut = Cut::RemoveInside;
        let change = timed(&format!("remove inside, {name}"), || {
            edit.cut(&scissor, &mut go)
        })?;
        println!(
            "  {} voxels, {:.0} ml, step of {:.2} MiB",
            change.voxels(),
            change.ml(),
            change.bytes() as f64 / f64::from(1 << 20)
        );
        timed("  apply", || edit.apply(change))?;
        timed("  undo", || edit.undo());
        timed("  redo", || edit.redo());
        timed("  undo", || edit.undo());
    }

    let options = PickOptions::new(Criterion::Range {
        low: 300.0,
        high: f64::INFINITY,
    });
    let seed = [256, 366, slices / 2];
    let whole = timed("bone, nothing hidden", || {
        edit.pick(&volume, seed, &options, &mut go)
    })?;
    println!(
        "  {} voxels, {:.0} ml, {} others",
        whole.voxels, whole.ml, whole.others
    );
    let vessel = [256, 317, slices / 2];
    let found = timed("vessel", || edit.pick(&volume, vessel, &options, &mut go))?;
    timed("  apply", || edit.apply(found.change))?;
    let bone = timed("bone, something hidden", || {
        edit.pick(&volume, seed, &options, &mut go)
    })?;
    println!(
        "  step of {:.2} MiB",
        bone.change.bytes() as f64 / f64::from(1 << 20)
    );
    let applied = timed("  apply", || edit.apply(bone.change))?;

    let mut visible = timed("bytes for the mask", || edit.visible())?;
    timed("bytes again, within the box", || {
        edit.update_visible(&mut visible, &applied.bounds)
    })?;
    drop(timed("masked copy", || edit.masked(&volume, f32::NAN))?);
    let all = timed("restore all", || edit.restore_all())?;
    timed("  apply", || edit.apply(all))?;
    println!(
        "undo takes {:.2} MiB",
        edit.undo_bytes() as f64 / f64::from(1 << 20)
    );

    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    println!("{}", adapter.get_info().name);
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    for depth in [slices, 1000] {
        let dims = [512, 512, depth];
        visible.clear();
        visible.extend((0..512usize * 512 * depth as usize).map(|i| u8::from(i / 40 % 44 >= 24)));
        for _ in 0..3 {
            timed(&format!("upload of a mask of {depth} slices"), || {
                let mask = VolumeMask::upload(&device, &queue, dims, &visible)?;
                queue.submit([]);
                device.poll(wgpu::PollType::wait_indefinitely())?;
                Ok::<_, Box<dyn std::error::Error>>(mask)
            })?;
        }
    }
    Ok(())
}
