//! Drawings and measurements of the user on paper.

mod common;

use common::{Dots, Image, Source, draw};
use viewer_engine::{Command, Grid, Interpolation, Zoom};
use viewer_film::{
    Ends, Film, Layout, Mark, Paper, Picture, Rect, Scaling, Surface, Typesetter, Unseen,
};

const RED: [u8; 3] = [255, 0, 0];

/// 40 columns and 20 rows of 0.5 x 0.8 mm: 20 x 16 mm.
fn block(x: u32, y: u32) -> f32 {
    f32::from(u8::from((150..190).contains(&x) && (40..60).contains(&y))) * 700.0
}

fn image(value: fn(u32, u32) -> f32) -> Image {
    Image {
        size: [256, 161],
        spacing: Some([0.5, 0.8]),
        value,
        ..Image::default()
    }
}

fn edge(points: &[[f64; 2]], closed: bool, alpha: f64) -> Mark {
    Mark::Line {
        points: points.to_vec(),
        closed,
        ends: Ends::Plain,
        dashed: false,
        width: 1.0,
        color: RED,
        alpha,
    }
}

const CORNERS: [[f64; 2]; 4] = [[149.5, 39.5], [189.5, 39.5], [189.5, 59.5], [149.5, 59.5]];

fn covered() -> Mark {
    Mark::Area {
        at: [150, 40],
        size: [40, 20],
        inside: vec![1; 800].into(),
        color: RED,
        alpha: 1.0,
    }
}

fn label(text: &str, around: &[[f64; 2]]) -> Mark {
    Mark::Label {
        around: around.to_vec(),
        lines: vec![text.into()],
        color: RED,
        moved: None,
    }
}

fn page(layout: Layout, picture: &Picture, marks: Vec<Vec<Mark>>) -> Film {
    let picture = Picture {
        maker: None,
        marks: marks.into(),
        ..picture.clone()
    };
    Film::new(Paper::new([210.0, 297.0]), layout, vec![picture]).unwrap()
}

/// Edges in mm of the dots that are something, and how much of the paper they cover, mm².
fn found(surface: Surface, is: impl Fn(u32, u32) -> bool) -> ([f64; 4], f64) {
    let mut ends = [f64::INFINITY, f64::INFINITY, 0.0, 0.0];
    let mut count = 0.0;
    let mm = |v: u32, i: usize| f64::from(v) * 25.4 / surface.dpi[i];
    for y in 0..surface.size[1] {
        for x in 0..surface.size[0] {
            if is(x, y) {
                count += 1.0;
                ends[0] = ends[0].min(mm(x, 0));
                ends[1] = ends[1].min(mm(y, 1));
                ends[2] = ends[2].max(mm(x + 1, 0));
                ends[3] = ends[3].max(mm(y + 1, 1));
            }
        }
    }
    (ends, count * mm(1, 0) * mm(1, 1))
}

fn is_red(c: [u8; 3]) -> bool {
    c[0] > 120 && c[1] < 60 && c[2] < 60
}

fn red(dots: &Dots) -> ([f64; 4], f64) {
    found(dots.surface, |x, y| is_red(dots.at(x, y)))
}

#[test]
fn drawings_stay_on_the_anatomy_however_the_image_is_shown() {
    let views: Vec<(&str, Vec<Command>)> = vec![
        ("as it is", vec![]),
        ("flipped", vec![Command::FlipHorizontal]),
        ("upside down", vec![Command::FlipVertical]),
        (
            "a quarter",
            vec![Command::Rotate(std::f64::consts::FRAC_PI_2)],
        ),
        ("turned", vec![Command::Rotate(0.5)]),
        (
            "all of it",
            vec![
                Command::FlipHorizontal,
                Command::Rotate(-0.7),
                Command::SetZoom(Zoom::Scale(2.6)),
                Command::Pan {
                    dx: -50.0,
                    dy: 40.0,
                },
            ],
        ),
    ];
    for scaling in [Scaling::Fit, Scaling::TrueSize] {
        for (name, commands) in &views {
            let mut source = Source::default();
            let mut show = |value| {
                let mut picture = source.add(&image(value));
                for c in commands {
                    picture.viewport.apply(c.clone());
                }
                let sharp = Command::SetInterpolation(Interpolation::Nearest);
                picture.viewport.apply(sharp);
                picture
            };
            let (with, without) = (show(block), show(|_, _| 0.0));
            let layout = || Layout {
                scaling,
                ..Layout::default()
            };
            let surface = Paper::new([210.0, 297.0]).surface([150.0; 2]);
            let dots = |picture, marks| {
                let film = page(layout(), picture, marks);
                draw(&film, 0, surface, &source, 300)
            };
            let anatomy = dots(&with, vec![]);
            let nothing = dots(&without, vec![]);
            let (at, size) = found(surface, |x, y| {
                anatomy.at(x, y)[0].abs_diff(nothing.at(x, y)[0]) > 90
            });
            assert!(size > 50.0, "{name}: {size}");
            // Only the edges of dots can differ.
            let whole = red(&dots(&without, vec![vec![covered()]]));
            let line = red(&dots(&without, vec![vec![edge(&CORNERS, true, 1.0)]]));
            println!(
                "{name} {scaling:?}: {at:.2?} {:.2?} {:.2?}",
                whole.0, line.0
            );
            let share = whole.1 / size;
            assert!((share - 1.0).abs() < 0.03, "{name}: {share}");
            for i in 0..4 {
                assert!((whole.0[i] - at[i]).abs() < 0.4, "{name}: {at:?} {whole:?}");
                assert!((line.0[i] - at[i]).abs() < 0.5, "{name}: {at:?} {line:?}");
            }
            if scaling == Scaling::TrueSize {
                assert!((whole.1 - 320.0).abs() < 5.0, "{name}: {}", whole.1);
            }
        }
    }
}

#[test]
fn a_length_and_an_area_are_as_long_and_as_large_on_paper() {
    let mut source = Source::default();
    let picture = source.add(&image(|_, _| 0.0));
    let layout = || Layout {
        scaling: Scaling::TrueSize,
        ..Layout::default()
    };
    let surface = Paper::new([210.0, 297.0]).surface([600.0; 2]);
    // 100 mm across, 60 mm down.
    for (points, axis, length) in [
        ([[28.0, 70.0], [228.0, 70.0]], 0, 100.0),
        ([[100.0, 20.0], [100.0, 95.0]], 1, 60.0),
    ] {
        let film = page(layout(), &picture, vec![vec![edge(&points, false, 1.0)]]);
        let (ends, thick) = red(&draw(&film, 0, surface, &source, 500));
        // Round ends make it longer by as much as it is wide.
        let wide = thick / length;
        let measured = ends[axis + 2] - ends[axis] - wide;
        println!("{measured:.3} mm, {wide:.3} mm wide");
        assert!((measured - length).abs() < 0.1, "{measured}");
    }
    let film = page(layout(), &picture, vec![vec![covered()]]);
    let (_, area) = red(&draw(&film, 0, surface, &source, 500));
    println!("{area:.2} mm²");
    assert!((area - 320.0).abs() < 1.5, "{area}");
}

#[test]
fn what_can_be_seen_through_is_not_darker_where_lines_meet() {
    let mut source = Source::default();
    let picture = source.add(&image(|_, _| 0.0));
    let zigzag: Vec<_> = (0..60)
        .map(|i| [100.0 + f64::from(i), 60.0 + f64::from(i % 2) * 4.0])
        .collect();
    let film = page(
        Layout::default(),
        &picture,
        vec![vec![edge(&zigzag, false, 0.5)]],
    );
    let surface = film.paper().surface([200.0; 2]);
    let dots = draw(&film, 0, surface, &source, 300);
    let most = dots.rgb.chunks(3).filter(|c| c[0] > 0 && c[1] == 0);
    let most = most.map(|c| c[0]).max().unwrap();
    assert!((126..=129).contains(&most), "{most}");
}

#[test]
fn what_is_not_on_the_paper_is_counted_before() {
    let mut source = Source::default();
    let mut picture = source.add(&image(|_, _| 0.0));
    let marks = || {
        vec![
            vec![covered(), label("Area 3.20 cm²", &CORNERS)],
            vec![label("Point", &[[20.0, 140.0]])],
        ]
    };
    let layout = |rows, columns| Layout {
        grid: Grid::new(rows, columns),
        ..Layout::default()
    };
    let mut texts = Typesetter::default();
    let mut unseen = |film: Film| film.unseen(0, &mut texts);
    let none = Unseen::default();
    assert_eq!(unseen(page(layout(1, 1), &picture, marks())), none);
    // A word that is wider than its image.
    let long = vec![vec![covered(), label(&"W".repeat(200), &CORNERS)]];
    let one = Unseen { no_room: 1, ..none };
    assert_eq!(unseen(page(layout(1, 1), &picture, long)), one);
    // More text than there is room for.
    let many = vec![vec![covered(), label("Area 3.20 cm²", &CORNERS)]; 200];
    assert!(unseen(page(layout(4, 4), &picture, many)).no_room > 50);
    // Only a corner of the image is on the screen.
    picture.viewport.apply(Command::SetZoom(Zoom::Scale(8.0)));
    picture.viewport.apply(Command::Pan {
        dx: -336.0,
        dy: 0.0,
    });
    let seen = unseen(page(layout(1, 1), &picture, marks()));
    assert_eq!(seen.outside, 1, "{seen:?}");
    // Nobody knows where this is.
    let nowhere = vec![vec![label("?", &[[f64::NAN, 1.0]])]];
    assert_eq!(unseen(page(layout(1, 1), &picture, nowhere)).outside, 1);
}

#[test]
fn text_of_drawings_covers_neither_other_text_nor_the_side_letters() {
    let mut source = Source::default();
    let picture = source.add(&image(|_, _| 0.0));
    // Six in the same place, as many as have room.
    let all = |n: usize| vec![vec![label("Length 100.0 mm", &CORNERS)]; n];
    let layout = || Layout {
        text: false,
        ..Layout::default()
    };
    let surface = Paper::new([210.0, 297.0]).surface([200.0; 2]);
    let ink = |n| {
        let film = page(layout(), &picture, all(n));
        assert_eq!(
            film.unseen(0, &mut Typesetter::default()),
            Unseen::default()
        );
        let dots = draw(&film, 0, surface, &source, 300);
        let white = dots.rgb.chunks(3).filter(|c| c.iter().all(|v| *v > 200));
        (red(&dots).1, white.count())
    };
    let (none, one, six) = (ink(0), ink(1), ink(6));
    assert!(none.0 < 0.01 && one.0 > 1.0, "{none:?} {one:?}");
    // Each can be read in full, with a line to its place where it is far away.
    assert!(six.0 > one.0 * 5.9, "{one:?} {six:?}");
    assert!(six.1 == none.1, "{none:?} {six:?}");
}

/// The values are not beside their ROI when all places there belong to others.
#[test]
fn text_of_drawings_covers_no_other_drawing_while_there_is_room() {
    let mut source = Source::default();
    let picture = source.add(&image(|_, _| 0.0));
    let block = |at: [i32; 2], size: [u32; 2]| Mark::Area {
        at,
        size,
        inside: vec![1; (size[0] * size[1]) as usize].into(),
        color: [0, 255, 0],
        alpha: 1.0,
    };
    let others = [
        block([90, 0], [55, 100]),
        block([195, 0], [55, 100]),
        block([90, 0], [160, 34]),
        block([90, 66], [160, 34]),
    ];
    let marks = |own: Mark| {
        let others = others.iter().cloned().map(|m| vec![m]);
        others.chain([vec![own]]).collect::<Vec<_>>()
    };
    let surface = Paper::new([210.0, 297.0]).surface([100.0; 2]);
    let inks = |own| {
        let film = page(Layout::default(), &picture, marks(own));
        let dots = draw(&film, 0, surface, &source, 300);
        let green = dots.rgb.chunks(3).filter(|c| c[1] > 200 && c[0] < 60);
        (green.count(), red(&dots).1)
    };
    // Only the line to the value crosses one of them.
    let without = inks(edge(&CORNERS, true, 0.0));
    let with = inks(label("Area 3.20 cm\u{b2}", &CORNERS));
    assert!(with.1 > without.1 + 5.0, "{without:?} {with:?}");
    assert!(with.0 * 100 > without.0 * 97, "{without:?} {with:?}");
}

#[test]
fn the_page_says_that_names_are_left_out() {
    let mut source = Source::default();
    let picture = source.add(&image(|_, _| 0.0));
    let dots = |withheld, source: &Source| {
        let picture = Picture {
            withheld,
            ..picture.clone()
        };
        let film = page(Layout::default(), &picture, vec![]);
        let cell: Rect = film.on_page(0).next().unwrap().1;
        let surface = film.paper().surface([100.0; 2]);
        (draw(&film, 0, surface, source, 300), cell)
    };
    let ((none, cell), (two, _)) = (dots(0, &source), dots(2, &source));
    let (at, ink) = found(none.surface, |x, y| none.at(x, y) != two.at(x, y));
    assert!(ink > 5.0 && at[3] < cell.y, "{at:?} {ink}");
}

#[test]
fn typed_text_stays_readable_beside_values() {
    let mut source = Source::default();
    let picture = source.add(&image(|_, _| 0.0));
    let typed = || {
        vec![Mark::Text {
            // Where the values of the block would go.
            at: [195.0, 60.0],
            text: "Seen here".into(),
            size: 14.0,
            color: [0, 0, 255],
        }]
    };
    let surface = Paper::new([210.0, 297.0]).surface([200.0; 2]);
    let blue = |marks| {
        let dots = draw(
            &page(Layout::default(), &picture, marks),
            0,
            surface,
            &source,
            300,
        );
        let blue = dots.rgb.chunks(3).filter(|c| c[2] > 150 && c[0] < 60);
        blue.count()
    };
    let alone = blue(vec![typed()]);
    assert!(alone > 50);
    assert_eq!(
        blue(vec![typed(), vec![label("Area 3.20 cm²", &CORNERS)]]),
        alone
    );
}
