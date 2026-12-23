//! Time and peak memory of every step on a generated CT-like volume.
//!
//! usage: bench [slices, 400 by default]

#[path = "../tests/common/mod.rs"]
#[allow(dead_code)]
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use viewer_surface::*;
use viewer_types::{PlaneGeometry, Volume};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: passes everything on to the system allocator and only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        PEAK.fetch_max(
            NOW.fetch_add(layout.size(), Relaxed) + layout.size(),
            Relaxed,
        );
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
        "{name}: {:.2} s, {} MiB at most on top of the input",
        start.elapsed().as_secs_f64(),
        (PEAK.load(Relaxed) - before) >> 20
    );
    result
}

/// Soft tissue with rods of bone and noise of +-40.
fn phantom(slices: u32) -> Volume {
    let mut noise = common::Noise(1);
    let mut voxels = Vec::with_capacity(512 * 512 * slices as usize);
    for z in 0..slices {
        for y in 0..512 {
            for x in 0..512 {
                let [x, y, z] = [x, y, z].map(f64::from);
                let body = ((x - 256.0) / 230.0).hypot((y - 256.0) / 170.0) < 1.0;
                let sway = 10.0 * (z / 25.0).sin();
                let cell = [
                    (x + sway).rem_euclid(80.0) - 40.0,
                    y.rem_euclid(80.0) - 40.0,
                ];
                let bone = 18.0 + 4.0 * (z / 6.0).sin() - cell[0].hypot(cell[1]);
                let value = match body {
                    false => -1000.0,
                    true => 40.0 + 800.0 * (bone / 2.0).clamp(0.0, 1.0),
                };
                voxels.push(value as f32 + 80.0 * (noise.next() - 0.5));
            }
        }
    }
    Volume {
        dims: [512, 512, slices],
        voxels: voxels.into(),
        first_slice: PlaneGeometry {
            origin: [-180.0, -180.0, -200.0],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.7,
            row_spacing: 0.7,
        },
        slice_step: [0.0, 0.0, 1.0],
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let slices = match std::env::args().nth(1) {
        Some(n) => n.parse()?,
        None => 400,
    };
    let volume = phantom(slices);
    println!("512 x 512 x {slices}, {} MiB", volume.voxels.len() >> 18);
    let control = Control::default();
    let mut mesh = timed("extract bone", || {
        extract(&volume, &Options::new(300.0, Side::Above), &control)
    })?;
    println!("  {:?}", timed("measure", || mesh.stats())?);
    println!(
        "  {:?}",
        timed("largest part", || mesh.keep_parts(Keep::Largest(1)))?
    );
    let mut mesh = extract(&volume, &Options::new(300.0, Side::Above), &control)?;
    timed("smooth", || mesh.smooth(Smoothing::default(), &control))?;
    let how = Reduction {
        max_error_mm: Some(0.3),
        max_memory: 4 << 30,
        ..Default::default()
    };
    println!(
        "  {:?}",
        timed("reduce to 0.3 mm", || mesh.reduce(&how, &control))?
    );
    println!("  {:?}", mesh.stats()?);
    // The value of the tissue itself: a surface around the noise.
    match timed("extract noise", || {
        extract(&volume, &Options::new(40.0, Side::Above), &control)
    }) {
        Ok(mesh) => println!("  {} triangles", mesh.triangles.len()),
        Err(e) => println!("  {e}"),
    }
    Ok(())
}
