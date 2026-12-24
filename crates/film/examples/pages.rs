//! Writes pages with made-up images as PDF and PNG, to look at and to measure:
//! `cargo run -p viewer-film --example pages -- <folder>`

#[path = "../tests/common/mod.rs"]
mod common;

use common::{Image, Source, draw};
use std::sync::Arc;
use viewer_engine::{Clut, Command, Grid, Identity, Zoom};
use viewer_film::{Ends, Film, Layout, Mark, Paper, PdfWriter, Picture, Scaling};

/// A head seen from below: skull, brain, a bright spot on the patient's left, and a ruler of
/// 100 mm for 0.5 x 0.5 mm.
fn head(x: u32, y: u32) -> f32 {
    let r =
        |cx: f64, cy: f64, a: f64, b: f64| ((f64::from(x) - cx) / a).hypot((f64::from(y) - cy) / b);
    let ruler = (56..256).contains(&x) && (146..150).contains(&y);
    match () {
        () if ruler => 1000.0,
        () if r(156.0, 156.0, 110.0, 135.0) > 1.0 => 0.0,
        () if r(156.0, 156.0, 100.0, 125.0) > 1.0 => 900.0,
        () if r(205.0, 110.0, 16.0, 16.0) < 1.0 => 750.0,
        () => 300.0 + ((x / 8 + y / 8) % 2) as f32 * 60.0,
    }
}

fn main() {
    let folder = std::env::args().nth(1).expect("a folder");
    let folder = std::path::Path::new(&folder);
    std::fs::create_dir_all(folder).unwrap();
    let mut source = Source::default();
    let base = || Image {
        size: [312, 312],
        value: head,
        ..Image::default()
    };
    let one = source.add(&base());
    let unknown = source.add(&Image {
        spacing: None,
        ..base()
    });
    let detector = source.add(&Image {
        at_detector: true,
        ..base()
    });
    let changed = |command: &[Command]| {
        let mut p = one.clone();
        for c in command {
            p.viewport.apply(c.clone());
        }
        p
    };
    let mut marked = one.clone();
    marked.marks = Arc::new([
        vec![
            Mark::Line {
                points: vec![[205.0, 94.0], [205.0, 126.0]],
                closed: false,
                ends: Ends::Across,
                dashed: false,
                width: 1.5,
                color: [255, 220, 0],
                alpha: 1.0,
            },
            Mark::Label {
                around: vec![[205.0, 94.0], [205.0, 126.0]],
                lines: vec!["Length 16.0 mm".into()],
                color: [255, 220, 0],
                moved: None,
            },
        ],
        vec![
            Mark::Area {
                at: [100, 140],
                size: [30, 30],
                inside: (0..900)
                    .map(|i| {
                        let [x, y] = [i % 30, i / 30].map(|v| f64::from(v) - 14.5);
                        u8::from(x.hypot(y) < 14.0)
                    })
                    .collect(),
                color: [0, 200, 255],
                alpha: 0.5,
            },
            Mark::Label {
                around: vec![[99.5, 139.5], [129.5, 169.5]],
                lines: vec!["Brush".into(), "Area 1.54 cm²".into()],
                color: [0, 200, 255],
                moved: None,
            },
        ],
        vec![Mark::Ring {
            at: [160.0, 80.0],
            width: 1.5,
            color: [255, 0, 255],
            alpha: 1.0,
        }],
    ]);
    let mut gone = one.clone();
    gone.source.frame = 9;
    let many: Vec<Picture> = vec![
        one.clone(),
        changed(&[Command::FlipHorizontal]),
        changed(&[Command::Rotate(0.5)]),
        changed(&[Command::SetZoom(Zoom::Scale(6.0))]),
        changed(&[Command::ToggleInvert]),
        changed(&[Command::SetClut(Clut::Named("Viridis".into()))]),
        marked,
        gone,
    ];
    let grid = |rows, columns| Layout {
        grid: Grid::new(rows, columns),
        ..Layout::default()
    };
    let a4 = Paper::new([210.0, 297.0]);
    let wide = Paper::new([297.0, 210.0]);
    let jobs: Vec<(&str, Paper, Layout, Vec<Picture>)> = vec![
        (
            "true-size",
            a4,
            Layout {
                scaling: Scaling::TrueSize,
                ..grid(1, 1)
            },
            vec![one.clone()],
        ),
        ("fitted", a4, grid(3, 2), many.clone()),
        (
            "many",
            wide,
            grid(5, 8),
            many.iter().cycle().take(40).cloned().collect(),
        ),
        (
            "mixed",
            wide,
            Layout {
                scaling: Scaling::TrueSize,
                identity: Identity::Hide,
                ..grid(1, 3)
            },
            vec![one, detector, unknown],
        ),
    ];
    for (name, paper, layout, pictures) in jobs {
        let film = Film::new(paper, layout, pictures).unwrap();
        let surface = paper.surface([300.0; 2]);
        let file = std::fs::File::create(folder.join(format!("{name}.pdf"))).unwrap();
        let mut pdf = PdfWriter::new(std::io::BufWriter::new(file)).unwrap();
        for page in 0..film.pages() {
            let dots = draw(&film, page, surface, &source, 256);
            pdf.begin_page(&surface).unwrap();
            pdf.band(&dots.rgb).unwrap();
            pdf.end_page().unwrap();
            dots.png(&folder.join(format!("{name}-{}.png", page + 1)));
            println!("{name}, page {}: {:?}", page + 1, dots.outcome);
        }
        pdf.finish().unwrap();
    }
}
