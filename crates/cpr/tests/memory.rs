//! Paths and images take the memory that the documentation says. Alone in this program, because
//! it counts every allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use viewer_cpr::*;
use viewer_types::{PlaneGeometry, Volume};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is passed on to the system allocator with the same arguments.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
        PEAK.fetch_max(now, Ordering::SeqCst);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Ordering::SeqCst);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Bytes allocated at most at one time while `f` ran, beyond those before it.
fn peak<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = NOW.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let result = f();
    (result, PEAK.load(Ordering::SeqCst) - before)
}

#[test]
fn memory_is_bounded() {
    // The most points, each with a sharp turn, in many shapes.
    let mut worst = 0;
    let mut accepted = 0;
    for shape in 0..60u32 {
        let points: Vec<[f64; 3]> = (0..MAX_POINTS)
            .map(|i| {
                let k = f64::from(i as u32 * (shape + 3) % 17) - 8.0;
                let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                let width = 0.2 + 0.07 * f64::from(shape);
                [side * width, k * width * 0.1, i as f64 * width * 0.3]
            })
            .collect();
        let (path, bytes) = peak(|| Path::new(&points, None));
        accepted += usize::from(path.is_ok());
        worst = worst.max(bytes);
    }
    println!("{accepted} paths, at most {:.1} MB", worst as f64 / 1e6);
    assert!(accepted > 30);
    assert!(worst < 30_000_000);

    let volume = Volume {
        dims: [8, 8, 8],
        voxels: vec![1.0; 512].into(),
        first_slice: PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        },
        slice_step: [0.0, 0.0, 1.0],
    };
    let path = Arc::new(Path::new(&[[0.0; 3], [0.0, 0.0, 409.5]], None).unwrap());
    let options = |width_mm| StraightenedOptions {
        pixel_mm: 0.1,
        width_mm,
        turn: 0.0,
        slab: CurvedSlab::default(),
    };
    let view = Straightened::new(path.clone(), options(409.6)).unwrap();
    assert_eq!(view.size(), [4096, 4096]);
    let (image, bytes) = peak(|| compute(&view, &volume, 0.0, &|| false).unwrap());
    let pixels = 4096 * 4096;
    assert_eq!(image.values().len(), pixels);
    println!("largest image: {:.1} MB", bytes as f64 / 1e6);
    assert!(bytes < 5 * pixels + 200_000);
    drop(image);

    // All of a volume of two million voxels is taken for the vessel, which is the worst case;
    // then a sponge, with a wall everywhere.
    for sponge in [false, true] {
        let side = 128u32;
        let count = side.pow(3) as usize;
        let hole = |i: usize| {
            let v = [i % 128, i / 128 % 128, i / 128 / 128];
            sponge && v.iter().all(|n| n % 2 == 1)
        };
        let volume = Volume {
            dims: [side; 3],
            voxels: (0..count)
                .map(|i| if hole(i) { 0.0 } else { 100.0 })
                .collect(),
            ..volume.clone()
        };
        let options = CentrelineOptions {
            range: Some([50.0, 150.0]),
            ..Default::default()
        };
        let far = [f64::from(side) - 2.0; 3];
        let (found, bytes) = peak(|| find_centreline(&volume, [0.0; 3], far, &options, &|| false));
        println!(
            "centreline, sponge {sponge}: {:.1} bytes per voxel, {:?}",
            bytes as f64 / count as f64,
            found.map(|f| f.points.len())
        );
        assert!(bytes < 60 * count);
    }
    // One column more is refused before anything is allocated for it.
    let (refused, bytes) = peak(|| Straightened::new(path, options(409.7)).is_err());
    assert!(refused && bytes < 1000);
}
