//! Building takes the memory it says: the volume and two slices. Alone in this program,
//! because it counts every allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use viewer_engine::{CancelToken, FrameHeader, LoadError, LoadedFrame};
use viewer_mpr::*;
use viewer_types::{Frame, Pixels, PlaneGeometry, VoiFunction};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// The largest single request that is let through.
static LARGEST: AtomicUsize = AtomicUsize::new(usize::MAX);

// SAFETY: every call is passed on to the system allocator with the same arguments.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() > LARGEST.load(Ordering::SeqCst) {
            return std::ptr::null_mut();
        }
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

const SIDE: usize = 256;

/// One in ten slices is missing.
struct Slices(usize);

impl Slices {
    fn head(&self, index: usize) -> FrameHeader {
        FrameHeader {
            width: SIDE as u32,
            height: SIDE as u32,
            geometry: Some(PlaneGeometry {
                origin: [0.0, 0.0, (index + index / 9) as f64],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 1.0, 0.0],
                col_spacing: 1.0,
                row_spacing: 1.0,
            }),
            ..FrameHeader::default()
        }
    }
}

impl Frames for Slices {
    fn len(&self) -> usize {
        self.0
    }

    fn header(&self, index: usize, _: &CancelToken) -> Result<Arc<FrameHeader>, LoadError> {
        Ok(Arc::new(self.head(index)))
    }

    fn load(&self, index: usize, _: &CancelToken) -> Result<Arc<LoadedFrame>, LoadError> {
        let frame = Frame {
            width: SIDE as u32,
            height: SIDE as u32,
            pixels: Pixels::Gray(std::iter::repeat_n(index as f32, SIDE * SIDE).collect()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        let header = Arc::new(self.head(index));
        Ok(Arc::new(LoadedFrame::new(frame, header)))
    }
}

#[test]
fn building_needs_the_volume_and_two_slices() {
    let slice = SIDE * SIDE * 4;
    // 90 frames with 9 holes between them.
    let expected = (99 + 2) * slice;
    let before = NOW.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let options = BuildOptions::default();
    let build = || build_volume(&Slices(90), &options, &CancelToken::default(), &mut |_| {});
    let built = build().unwrap();
    let peak = PEAK.load(Ordering::SeqCst) - before;
    println!("peak {peak} bytes, volume and two slices {expected}");
    assert_eq!(built.volume().dims[2], 99);
    // Less than one slice for headers and lists.
    assert!(peak < expected + slice, "{peak} > {expected}");

    // A failed allocation is an error, not the end of the program.
    LARGEST.store(50 * slice, Ordering::SeqCst);
    let error = build().unwrap_err();
    LARGEST.store(usize::MAX, Ordering::SeqCst);
    let needed = expected as u64;
    assert_eq!(error, BuildError::OutOfMemory { needed });
}
