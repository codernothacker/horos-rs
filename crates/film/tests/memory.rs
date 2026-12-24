//! Alone in its program, because it counts all memory of it.

mod common;

use common::{Image, Source};
use std::alloc::{GlobalAlloc, Layout as Block, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use viewer_film::{Film, Layout, Paper, PdfWriter, Typesetter};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

// SAFETY: passes everything on.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, block: Block) -> *mut u8 {
        let now = NOW.fetch_add(block.size(), Relaxed) + block.size();
        MOST.fetch_max(now, Relaxed);
        unsafe { System.alloc(block) }
    }

    unsafe fn dealloc(&self, at: *mut u8, block: Block) {
        NOW.fetch_sub(block.size(), Relaxed);
        unsafe { System.dealloc(at, block) }
    }
}

#[global_allocator]
static MEMORY: Counting = Counting;

#[test]
fn a3_at_600_dpi_needs_a_part_of_the_page_only() {
    let mut source = Source::default();
    let picture = source.add(&Image {
        size: [512, 512],
        value: |x, y| (x + y) as f32,
        ..Image::default()
    });
    let film = Film::new(Paper::new([297.0, 420.0]), Layout::default(), vec![picture]).unwrap();
    let surface = film.paper().surface([600.0; 2]);
    assert_eq!(surface.size, [7016, 9921]);
    let whole = 7016 * 9921 * 3;
    let mut texts = Typesetter::default();
    let before = NOW.load(Relaxed);
    MOST.store(before, Relaxed);
    let mut pdf = PdfWriter::new(std::io::sink()).unwrap();
    pdf.begin_page(&surface).unwrap();
    let cancel = Default::default();
    film.render(
        0,
        &surface,
        &source,
        &mut texts,
        &cancel,
        128,
        &mut |band| pdf.band(band.rgb),
    )
    .unwrap();
    pdf.end_page().unwrap();
    pdf.finish().unwrap();
    let used = MOST.load(Relaxed) - before;
    println!("{} MB for a page of {} MB", used >> 20, whole >> 20);
    assert!(used < whole / 4, "{used}");
}
