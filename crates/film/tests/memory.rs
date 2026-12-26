//! Alone in its program, because it counts all memory of it.

mod common;

use common::{Image, Source};
use std::alloc::{GlobalAlloc, Layout as Block, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use viewer_engine::{
    CancelToken, FrameHeader, FrameSource, Grid, LoadError, LoadedFrame, Viewport,
};
use viewer_film::{Film, Layout, Paper, PdfWriter, Picture, Surface, Typesetter};
use viewer_types::FrameRef;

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

/// One after the other.
static TURN: Mutex<()> = Mutex::new(());

/// Memory that a page needs at the most.
fn page(film: &Film, surface: &Surface, source: &dyn FrameSource) -> usize {
    let mut texts = Typesetter::default();
    let before = NOW.load(Relaxed);
    MOST.store(before, Relaxed);
    let mut pdf = PdfWriter::new(std::io::sink()).unwrap();
    pdf.begin_page(surface).unwrap();
    let cancel = CancelToken::default();
    let outcome = film
        .render(0, surface, source, &mut texts, &cancel, 128, &mut |band| {
            pdf.band(band.rgb)
        })
        .unwrap();
    assert_eq!(outcome.missing, 0);
    pdf.end_page().unwrap();
    pdf.finish().unwrap();
    MOST.load(Relaxed) - before
}

fn none() -> FrameRef {
    FrameRef {
        path: "".into(),
        frame: 0,
    }
}

/// Makes its images when they are wanted, as a file does.
struct Mammograms;

const MAMMOGRAM: Image = Image {
    by_hand: false,
    changed: false,
    name: "Example^Anna",
    size: [4096, 5120],
    spacing: Some([0.05, 0.05]),
    at_detector: true,
    value: |x, y| ((x + y) % 1000) as f32,
};

impl FrameSource for Mammograms {
    fn header(&self, _: &FrameRef) -> Result<FrameHeader, LoadError> {
        let small = Image {
            size: [1, 1],
            ..MAMMOGRAM
        };
        let header = (*small.load().header).clone();
        let [width, height] = MAMMOGRAM.size;
        Ok(FrameHeader {
            width,
            height,
            ..header
        })
    }

    fn decode(&self, _: &FrameRef, _: &CancelToken) -> Result<LoadedFrame, LoadError> {
        Ok(MAMMOGRAM.load())
    }
}

#[test]
fn a_row_of_mammograms_does_not_need_all_of_them() {
    let _turn = TURN.lock();
    let header = Arc::new(Mammograms.header(&none()).unwrap());
    let pictures = (0..8).map(|_| Picture {
        source: none(),
        header: Arc::clone(&header),
        viewport: Viewport::new(1, [512.0; 2]),
        maker: None,
        marks: [].into(),
        withheld: 0,
        shutter: None,
    });
    let layout = Layout {
        grid: Grid::new(1, 8),
        ..Layout::default()
    };
    let film = Film::new(Paper::new([420.0, 297.0]), layout, pictures.collect()).unwrap();
    // Making the numbers of one image here takes two to three times its room, which is also
    // about what decoding a file takes.
    let used = page(&film, &film.paper().surface([600.0; 2]), &Mammograms);
    let one = 4096 * 5120 * 4;
    println!(
        "{} MB for 8 images of {} MB side by side",
        used >> 20,
        one >> 20
    );
    assert!(used < 300 << 20, "{used}");
}

#[test]
fn a3_at_600_dpi_needs_a_part_of_the_page_only() {
    let _turn = TURN.lock();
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
    let used = page(&film, &surface, &source);
    println!("{} MB for a page of {} MB", used >> 20, whole >> 20);
    assert!(used < whole / 4, "{used}");
}
