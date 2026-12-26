mod common;

use common::{Dots, Image, Source, draw};
use std::sync::Arc;
use viewer_engine::{Clut, Command, Grid, Identity, Zoom};
use viewer_film::{Ends, Error, Film, Layout, Mark, Paper, Picture, Rect, Scale, Scaling, Surface};

const A4: [f64; 2] = [210.0, 297.0];

fn true_size() -> Layout {
    Layout {
        scaling: Scaling::TrueSize,
        ..Layout::default()
    }
}

fn film(layout: Layout, pictures: Vec<Picture>) -> Film {
    Film::new(Paper::new(A4), layout, pictures).unwrap()
}

/// Length in mm of the longest run of dots that `is` holds for, along a row or a column.
/// Edges count in part.
fn length(dots: &Dots, line: u32, down: bool, value: impl Fn([u8; 3]) -> f64) -> f64 {
    let axis = usize::from(down);
    let run = (0..dots.surface.size[axis]).map(|i| {
        value(if down {
            dots.at(line, i)
        } else {
            dots.at(i, line)
        })
    });
    let (mut best, mut now) = (0.0, 0.0);
    for v in run {
        now = if v > 0.0 { now + v } else { 0.0 };
        best = f64::max(best, now);
    }
    best * 25.4 / dots.surface.dpi[axis]
}

fn center(rect: Rect, surface: &Surface) -> [u32; 2] {
    let middle = [rect.x + rect.width / 2.0, rect.y + rect.height / 2.0];
    std::array::from_fn(|i| ((middle[i] - surface.origin[i]) * surface.dpi[i] / 25.4) as u32)
}

/// Two crossing lines of 100 mm: 200 columns of 0.5 mm, and 125 rows of 0.8 mm.
fn cross(x: u32, y: u32) -> f32 {
    let across = (28..228).contains(&x) && (76..=84).contains(&y);
    let down = (18..143).contains(&y) && (120..=134).contains(&x);
    f32::from(u8::from(across || down)) * 1000.0
}

fn unequal() -> Image {
    Image {
        size: [256, 161],
        spacing: Some([0.5, 0.8]),
        value: cross,
        ..Image::default()
    }
}

#[test]
fn a_hundred_millimetres_are_a_hundred_millimetres() {
    let mut source = Source::default();
    let picture = source.add(&unequal());
    let film = film(true_size(), vec![picture]);
    let (_, cell) = film.on_page(0).next().unwrap();
    // Whatever is on the image, white is the line and its corners text is far away.
    let white = |c: [u8; 3]| f64::from(c[0]) / 255.0;
    let whole = |dpi: [f64; 2]| film.paper().surface(dpi);
    // What a printer can reach begins somewhere, and dots need not be square.
    let mut part = whole([600.0, 300.0]);
    part.origin = [4.23, 6.35];
    part.size = [4700, 3300];
    for surface in [whole([300.0; 2]), whole([600.0; 2]), part] {
        let dots = draw(&film, 0, surface, &source, 200);
        let [x, y] = center(cell, &surface);
        let across = length(&dots, y, false, white);
        let down = length(&dots, x, true, white);
        println!(
            "{:?} dpi: {across:.3} mm across, {down:.3} mm down",
            surface.dpi
        );
        assert!((across - 100.0).abs() < 0.1, "{across}");
        assert!((down - 100.0).abs() < 0.1, "{down}");
    }
}

#[test]
fn turned_images_keep_their_size() {
    let mut source = Source::default();
    let mut picture = source.add(&unequal());
    picture
        .viewport
        .apply(Command::Rotate(std::f64::consts::FRAC_PI_2));
    picture.viewport.apply(Command::FlipHorizontal);
    picture.viewport.apply(Command::SetZoom(Zoom::Scale(7.0)));
    let film = film(true_size(), vec![picture]);
    let surface = film.paper().surface([300.0; 2]);
    let dots = draw(&film, 0, surface, &source, 200);
    let [x, y] = center(film.on_page(0).next().unwrap().1, &surface);
    for (line, down) in [(y, false), (x, true)] {
        let mm = length(&dots, line, down, |c| f64::from(c[0]) / 255.0);
        assert!((mm - 100.0).abs() < 0.1, "{mm}");
    }
}

/// The scale bar is the only thing with this colour when nothing else is written: it stands
/// alone at the bottom right of a black image.
#[test]
fn the_scale_bar_is_as_long_as_it_says() {
    for (scaling, spacing) in [
        (Scaling::TrueSize, [0.5, 0.5]),
        (Scaling::Fit, [0.5, 0.8]),
        (Scaling::Fit, [0.3, 0.2]),
    ] {
        let mut source = Source::default();
        let picture = source.add(&Image {
            spacing: Some(spacing),
            ..Image::default()
        });
        let layout = Layout {
            scaling,
            text: false,
            ..Layout::default()
        };
        let film = film(layout, vec![picture]);
        let (_, cell) = film.on_page(0).next().unwrap();
        // How long the image is on the paper, by hand: it is square in pixels.
        let shown = 256.0 * spacing[0].max(spacing[1]);
        let tall = 256.0 * spacing[1];
        let wide = 256.0 * spacing[0];
        let per_mm = match scaling {
            Scaling::TrueSize => 1.0,
            Scaling::Fit => (cell.width / wide).min(cell.height / tall),
        };
        assert!(shown > 0.0);
        // The longest of 1, 2 and 5 times a power of ten in a third of the width.
        let most = cell.width / 3.0 / per_mm;
        let label = [100.0, 50.0, 20.0, 10.0]
            .into_iter()
            .find(|mm| *mm <= most)
            .unwrap();

        let surface = film.paper().surface([600.0; 2]);
        let dots = draw(&film, 0, surface, &source, 500);
        let row = (cell.y + cell.height - 1.2 - 0.4 - 0.12) * 600.0 / 25.4;
        let mm = length(&dots, row as u32, false, |c| {
            // The margins of the page are white too.
            f64::from(c[0]) / 255.0
        });
        println!("{scaling:?} {spacing:?}: {label} mm in the patient, {mm:.3} on paper");
        assert!((mm - label * per_mm).abs() < 0.1, "{mm} for {label}");
    }
}

#[test]
fn bands_together_are_the_page() {
    let mut source = Source::default();
    let shade = |x: u32, y: u32| ((x * 7 + y * 3) % 1000) as f32;
    let mut pictures: Vec<Picture> = (0..5)
        .map(|i| {
            source.add(&Image {
                size: [200 + i * 40, 180],
                value: shade,
                ..Image::default()
            })
        })
        .collect();
    pictures[1].viewport.apply(Command::Rotate(0.4));
    // More pixels than dots, so its dots are kept instead.
    pictures[4] = source.add(&Image {
        size: [1500, 1100],
        value: shade,
        ..Image::default()
    });
    pictures[4].viewport.apply(Command::Rotate(1.0));
    pictures[2]
        .viewport
        .apply(Command::SetClut(Clut::Named("Viridis".into())));
    pictures[3].marks = Arc::new([
        vec![
            Mark::Line {
                points: vec![[20.0, 30.0], [150.0, 90.0], [400.0, 400.0]],
                closed: true,
                ends: Ends::Across,
                dashed: false,
                width: 2.0,
                color: [255, 200, 0],
                alpha: 0.7,
            },
            Mark::Label {
                around: vec![[20.0, 30.0], [150.0, 90.0]],
                lines: vec!["12.3 mm".into(), "45°".into()],
                color: [255, 200, 0],
                moved: Some([30.0, 60.0]),
            },
        ],
        vec![
            Mark::Ring {
                at: [90.0, 90.0],
                width: 2.0,
                color: [0, 200, 0],
                alpha: 0.5,
            },
            Mark::Text {
                at: [40.0, 40.0],
                text: "One\ntwo".into(),
                size: 14.0,
                color: [255, 200, 0],
            },
            Mark::Area {
                at: [60, 80],
                size: [30, 20],
                inside: (0..600).map(|i| u8::from(i % 3 > 0)).collect(),
                color: [0, 0, 255],
                alpha: 0.5,
            },
        ],
    ]);
    let film = film(
        Layout {
            grid: Grid::new(2, 2),
            ..Layout::default()
        },
        pictures,
    );
    assert_eq!(film.pages(), 2);
    let surface = Surface {
        origin: [5.0, 3.0],
        dpi: [150.0, 110.0],
        size: [1150, 1200],
    };
    for page in 0..2 {
        let once = draw(&film, page, surface, &source, 4096);
        for rows in [1, 7, 128] {
            assert!(
                draw(&film, page, surface, &source, rows).rgb == once.rgb,
                "{rows}"
            );
        }
    }
}

/// One image dot for each dot of the page, against the window calculated here.
#[test]
fn values_are_those_of_the_window() {
    let mut source = Source::default();
    let mut picture = source.add(&Image {
        size: [500, 500],
        value: |x, y| (x + y) as f32,
        ..Image::default()
    });
    picture.viewport.apply(Command::SetInvert(true));
    let layout = Layout {
        scaling: Scaling::TrueSize,
        text: false,
        ..Layout::default()
    };
    let film = film(layout, vec![picture]);
    let (_, cell) = film.on_page(0).next().unwrap();
    // Dots of 0.5 mm, and the grid of dots put on that of the pixels.
    let mut surface = film.paper().surface([50.8; 2]);
    let left = cell.x + cell.width / 2.0 - 125.0;
    let top = cell.y + cell.height / 2.0 - 125.0;
    surface.origin = [left + 50.0, top + 50.0];
    surface.size = [200, 200];
    let dots = draw(&film, 0, surface, &source, 33);
    for y in 60..140 {
        for x in 60..140 {
            let value = f64::from(x + 100 + y + 100);
            // Centre 500.5 and width 1001 go from 0 to 1000.
            let expected = 255.0 - value / 1000.0 * 255.0;
            let [r, g, b] = dots.at(x, y);
            assert!(
                r == g && g == b && (f64::from(r) - expected).abs() <= 0.51,
                "{r} {expected}"
            );
        }
    }
}

#[test]
fn small_details_do_not_fall_between_dots() {
    let mut source = Source::default();
    // One bright column in ten, far finer than the dots.
    let picture = source.add(&Image {
        size: [2000, 2000],
        spacing: Some([0.05, 0.05]),
        value: |x, _| if x % 10 == 3 { 1000.0 } else { 0.0 },
        ..Image::default()
    });
    let film = film(true_size(), vec![picture]);
    let surface = film.paper().surface([50.8; 2]);
    let dots = draw(&film, 0, surface, &source, 64);
    let [x, y] = center(film.on_page(0).next().unwrap().1, &surface);
    let line: Vec<u8> = (x - 60..x + 60).map(|x| dots.at(x, y)[0]).collect();
    let mean = line.iter().map(|v| f64::from(*v)).sum::<f64>() / line.len() as f64;
    assert!((mean - 25.5).abs() < 2.0, "{mean} {line:?}");
    assert!(line.iter().all(|v| *v > 0), "{line:?}");
}

#[test]
fn a_page_belongs_to_one_patient() {
    let mut source = Source::default();
    let one = source.add(&Image::default());
    let other = source.add(&Image {
        name: "Sample^Bo",
        ..Image::default()
    });
    let layout = |identity| Layout {
        grid: Grid::new(2, 2),
        identity,
        ..Layout::default()
    };
    let pictures = vec![one.clone(), one.clone(), other.clone(), one.clone()];
    let film = film(layout(Identity::Show), pictures.clone());
    let pages: Vec<usize> = (0..film.pages()).map(|p| film.on_page(p).count()).collect();
    assert_eq!(pages, [2, 1, 1]);

    // With hidden names nothing on the page depends on them.
    let surface = film.paper().surface([80.0; 2]);
    let page = |identity, i| {
        let film = Film::new(Paper::new(A4), layout(identity), pictures.clone()).unwrap();
        draw(&film, i, surface, &source, 99).rgb
    };
    assert!(
        page(Identity::Hide, 1) == {
            let mut film_of_one = pictures.clone();
            film_of_one[2] = one.clone();
            film_of_one[3] = other.clone();
            film_of_one.swap(2, 3);
            let film = Film::new(Paper::new(A4), layout(Identity::Hide), film_of_one).unwrap();
            draw(&film, 1, surface, &source, 99).rgb
        }
    );
    assert!(page(Identity::Show, 1) != page(Identity::Hide, 1));

    // Another file has come to this place since the page was planned.
    let mut swapped = Source::default();
    swapped.add(&Image {
        name: "Sample^Bo",
        ..Image::default()
    });
    let film = Film::new(Paper::new(A4), layout(Identity::Show), vec![one]).unwrap();
    assert_eq!(draw(&film, 0, surface, &swapped, 99).outcome.missing, 1);
    assert_eq!(draw(&film, 0, surface, &source, 99).outcome.missing, 0);
    // And one that is gone.
    let none = Source::default();
    assert_eq!(draw(&film, 0, surface, &none, 99).outcome.missing, 1);
}

#[test]
fn scale_is_only_claimed_when_it_is_known() {
    let mut source = Source::default();
    let known = source.add(&Image::default());
    let detector = source.add(&Image {
        at_detector: true,
        ..Image::default()
    });
    let unknown = source.add(&Image {
        spacing: None,
        ..Image::default()
    });
    let pictures = vec![known, detector, unknown];
    let layout = Layout {
        grid: Grid::new(3, 1),
        ..true_size()
    };
    let scales = |layout| film(layout, pictures.clone()).scales(0).collect::<Vec<_>>();
    assert_eq!(
        scales(layout.clone()),
        [Scale::True, Scale::TrueAtDetector, Scale::Unknown]
    );
    let fit = Layout {
        scaling: Scaling::Fit,
        ..layout
    };
    assert_eq!(scales(fit), [Scale::Fitted; 3]);
}

#[test]
fn what_makes_no_page_is_refused() {
    let mut source = Source::default();
    let picture = source.add(&Image::default());
    let make = |paper, layout, pictures| Film::new(paper, layout, pictures).err();
    let one = || vec![picture.clone()];
    assert_eq!(
        make(Paper::new(A4), Layout::default(), Vec::new()),
        Some(Error::Empty)
    );
    let many = Layout {
        grid: Grid::new(40, 1),
        ..Layout::default()
    };
    assert_eq!(make(Paper::new(A4), many, one()), Some(Error::NoRoom));
    for size in [[0.0, 297.0], [f64::NAN, 1.0], [1e9, 1e9]] {
        let error = make(Paper::new(size), Layout::default(), one());
        assert_eq!(error, Some(Error::BadPaper));
    }
    let film = film(Layout::default(), one());
    let cancel = viewer_engine::CancelToken::default();
    cancel.cancel();
    let surface = film.paper().surface([50.0; 2]);
    let mut texts = viewer_film::Typesetter::default();
    let stopped = film.render(0, &surface, &source, &mut texts, &cancel, 10, &mut |_| {
        Ok(())
    });
    assert_eq!(stopped, Err(Error::Cancelled));
    let mut endless = surface;
    endless.size = [u32::MAX, 1];
    let cancel = Default::default();
    let bad = film.render(0, &endless, &source, &mut texts, &cancel, 10, &mut |_| {
        Ok(())
    });
    assert_eq!(bad, Err(Error::BadPaper));
    // The printer is out of order.
    let failed = film.render(0, &surface, &source, &mut texts, &cancel, 10, &mut |_| {
        Err(std::io::Error::other("x").into())
    });
    assert!(matches!(failed, Err(Error::Output(_))));
}

/// Dots of a part of a page, given in mm.
fn part(dots: &Dots, area: Rect) -> Vec<[u8; 3]> {
    let at = |mm: f64, axis: usize| (mm * dots.surface.dpi[axis] / 25.4) as u32;
    let rows = at(area.y, 1)..at(area.y + area.height, 1);
    let columns = at(area.x, 0)..at(area.x + area.width, 0);
    rows.flat_map(|y| columns.clone().map(move |x| (x, y)))
        .map(|(x, y)| dots.at(x, y))
        .collect()
}

#[test]
fn text_can_be_read_on_white_and_white_ends_where_the_paper_begins() {
    let mut source = Source::default();
    let picture = source.add(&Image {
        value: |_, _| 1000.0,
        ..Image::default()
    });
    let film = film(Layout::default(), vec![picture]);
    let surface = film.paper().surface([300.0; 2]);
    let dots = draw(&film, 0, surface, &source, 200);
    let (_, cell) = film.on_page(0).next().unwrap();
    let middle = cell.y + cell.height / 2.0;
    // The letter at the left edge: white, on something that is much darker than the image.
    let letter = part(
        &dots,
        Rect {
            x: cell.x + 1.0,
            y: middle - 2.0,
            width: 2.0,
            height: 4.0,
        },
    );
    let white = letter.iter().filter(|c| c[0] > 250).count();
    let dark = letter.iter().filter(|c| c[0] < 110).count();
    assert!(white > 20 && dark > white, "{white} {dark}");
    // Nothing is in front of the rest.
    let free = part(
        &dots,
        Rect {
            x: cell.x + 20.0,
            y: middle - 2.0,
            width: 40.0,
            height: 4.0,
        },
    );
    assert!(free.iter().all(|c| *c == [255; 3]));
    let edge = Rect {
        x: cell.x - 0.5,
        y: middle + 20.0,
        width: 1.0,
        height: 0.1,
    };
    let edge = part(&dots, edge);
    assert!(edge.iter().any(|c| (90..200).contains(&c[0])), "{edge:?}");
}

#[test]
fn small_images_have_no_text_over_the_anatomy() {
    let page = |value: fn(u32, u32) -> f32, grid: Grid, text: bool| {
        let mut source = Source::default();
        let picture = source.add(&Image {
            value,
            ..Image::default()
        });
        let layout = Layout {
            grid,
            text,
            ..Layout::default()
        };
        let film = film(layout, vec![picture]);
        draw(&film, 0, film.paper().surface([200.0; 2]), &source, 200).rgb
    };
    let (small, large) = (Grid::new(8, 5), Grid::new(2, 1));
    let tissue = |_, _| 500.0;
    assert!(page(tissue, small, true) == page(tissue, small, false));
    assert!(page(tissue, large, true) != page(tissue, large, false));
    // Air around the patient has room for it.
    let air = |_, _| 0.0;
    assert!(page(air, small, true) != page(air, small, false));

    // Neither does the ground of text that stands beside the anatomy.
    fn head<const HALF: u32>(x: u32, y: u32) -> f32 {
        let across = (f64::from(x) - 128.0) / f64::from(HALF);
        let down = (f64::from(y) - 128.0) / 125.0;
        if across.hypot(down) < 1.0 {
            1000.0
        } else {
            0.0
        }
    }
    for head in [head::<80>, head::<90>, head::<110>] {
        let (with, without) = (page(head, small, true), page(head, small, false));
        assert!(with != without);
        let pairs = with.iter().zip(&without);
        let dimmed = pairs.filter(|(a, b)| **b > 240 && **a < 240).count();
        // The edge of a letter may touch it, a ground would dim hundreds.
        assert!(dimmed < 30, "{dimmed}");
    }

    // Letters and scale bar stay.
    let mut source = Source::default();
    let picture = source.add(&Image {
        value: tissue,
        ..Image::default()
    });
    let layout = Layout {
        grid: small,
        ..Layout::default()
    };
    let film = film(layout, vec![picture]);
    let dots = draw(&film, 0, film.paper().surface([300.0; 2]), &source, 200);
    let (_, cell) = film.on_page(0).next().unwrap();
    let whites = |x: f64, y: f64, width: f64, height: f64| {
        let area = Rect {
            x,
            y,
            width,
            height,
        };
        part(&dots, area).iter().filter(|c| c[0] > 240).count()
    };
    let (middle, down) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
    assert!(whites(cell.x + 0.5, down - 1.5, 2.5, 3.0) > 10);
    assert!(whites(cell.right() - 3.0, down - 1.5, 2.5, 3.0) > 10);
    assert!(whites(middle - 1.5, cell.y + 0.5, 3.0, 3.0) > 10);
    assert!(whites(middle, cell.bottom() - 4.0, cell.width / 2.0, 3.8) > 20);
}

/// Every object is where the table says, and the dots come back.
#[test]
fn a_pdf_holds_the_dots() {
    use std::io::Read;
    let mut pdf = viewer_film::PdfWriter::new(Vec::new()).unwrap();
    let surface = Paper::new([25.4, 50.8]).surface([20.0, 10.0]);
    assert_eq!(surface.size, [20, 20]);
    let rgb: Vec<u8> = (0..1200u32).map(|i| (i * i / 7) as u8).collect();
    pdf.begin_page(&surface).unwrap();
    assert!(pdf.begin_page(&surface).is_err() && pdf.finish().is_err());
    let mut pdf = viewer_film::PdfWriter::new(Vec::new()).unwrap();
    for _ in 0..2 {
        pdf.begin_page(&surface).unwrap();
        pdf.band(&rgb[..300]).unwrap();
        pdf.band(&rgb[300..]).unwrap();
        pdf.end_page().unwrap();
    }
    let file = pdf.finish().unwrap();
    // One character for each byte, so that places are the same.
    let ascii = |b: &u8| char::from(if b.is_ascii() { *b } else { b'?' });
    let text: String = file.iter().map(ascii).collect();
    assert_eq!(
        text.matches("/MediaBox [0 0 72.00000 144.00000]").count(),
        2
    );
    let table = text.split("startxref\n").nth(1).unwrap();
    let table: usize = table.lines().next().unwrap().parse().unwrap();
    let entries: Vec<&str> = text[table..].lines().skip(3).collect();
    let count = entries.iter().take_while(|l| l.ends_with(" n ")).count();
    assert_eq!(count, 2 + 2 * 4);
    for (i, entry) in entries[..count].iter().enumerate() {
        let at: usize = entry[..10].parse().unwrap();
        assert!(text[at..].starts_with(&format!("{} 0 obj\n", i + 1)));
    }
    let image = text.find("/Subtype /Image").unwrap();
    let from = image + text[image..].find("stream\n").unwrap() + 7;
    let mut rows = Vec::new();
    let mut dots = flate2::read::ZlibDecoder::new(&file[from..]);
    dots.read_to_end(&mut rows).unwrap();
    let mut back = Vec::new();
    for row in rows.as_chunks::<61>().0 {
        assert_eq!(row[0], 1);
        let mut line = row[1..].to_vec();
        for i in 3..60 {
            line[i] = line[i].wrapping_add(line[i - 3]);
        }
        back.extend(line);
    }
    assert!(back == rgb);
}

/// As much of the image as was on the screen, whatever the shape of the paper.
#[test]
fn an_enlarged_part_stays_that_part() {
    let mut source = Source::default();
    // Bright between columns 100 and 140.
    let mut picture = source.add(&Image {
        value: |x, _| f32::from(u8::from((100..140).contains(&x))) * 1000.0,
        ..Image::default()
    });
    // 512 dots wide: at 8 dots a column 64 columns are seen, the stripe is 40 of them.
    picture.viewport.apply(Command::SetZoom(Zoom::Scale(8.0)));
    picture
        .viewport
        .apply(Command::SetCenter(Some([119.5, 128.0])));
    let width = |picture: Picture| {
        let film = film(Layout::default(), vec![picture]);
        let cell = film.on_page(0).next().unwrap().1;
        let surface = film.paper().surface([300.0; 2]);
        let dots = draw(&film, 0, surface, &source, 200);
        let [_, y] = center(cell, &surface);
        length(&dots, y + 100, false, |c| f64::from(c[0]) / 255.0) / cell.width
    };
    assert!((width(picture.clone()) - 40.0 / 64.0).abs() < 1e-3);
    // Without a size of the screen, the whole image of 256 columns.
    picture.viewport.resize([1.0; 2]);
    assert!((width(picture) - 40.0 / 256.0).abs() < 1e-3);
}

#[test]
fn film_is_black_around_the_images_and_its_text_is_white() {
    let mut source = Source::default();
    let picture = source.add(&Image {
        // Every dot of the image is the same grey.
        value: |_, _| 500.5,
        ..Image::default()
    });
    let on = |black, picture| {
        let layout = Layout {
            black,
            ..true_size()
        };
        film(layout, vec![picture])
    };
    let (dark, light) = (on(true, picture.clone()), on(false, picture));
    let surface = dark.paper().surface([150.0; 2]);
    let [dark_dots, light_dots] = [&dark, &light].map(|f| draw(f, 0, surface, &source, 100));
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        width: dark.paper().size[0],
        height: dark.paper().size[1],
    };
    let (_, cell) = dark.on_page(0).next().unwrap();
    let above = Rect {
        height: cell.y - 0.5,
        ..whole
    };
    let below = Rect {
        y: cell.bottom() + 0.5,
        height: whole.height - cell.bottom() - 0.5,
        ..whole
    };
    for (i, area) in [above, below].into_iter().enumerate() {
        let (dark, light) = (part(&dark_dots, area), part(&light_dots, area));
        // Name and study above; the notes and the line of 50 mm below.
        assert!(dark.contains(&[255; 3]), "{i}");
        assert!(light.contains(&[0; 3]), "{i}");
        // One is the negative of the other.
        for (d, l) in dark.iter().zip(&light) {
            assert!(
                (0..3).all(|c| d[c].abs_diff(255 - l[c]) <= 1),
                "{d:?} {l:?}"
            );
        }
    }
    // The images are the same.
    let inside = cell.inset(1.0);
    assert!(part(&dark_dots, inside) == part(&light_dots, inside));
}

/// Free are the columns 10 to 29 and the rows 20 to 39 of a white image of 100 x 100 pixels.
#[test]
fn a_shutter_covers_the_image_on_paper_and_says_whose_it_is() {
    let mut source = Source::default();
    let image = Image {
        value: |_, _| 1000.0,
        ..Image::default()
    };
    let plain = source.add(&image);
    let [w, h] = [plain.header.width, plain.header.height].map(f64::from);
    let by_hand = viewer_engine::Covering::by_hand([w / 4.0, w / 2.0], [h / 4.0, h / 2.0]);
    let of_file = viewer_engine::Covering {
        by_hand: false,
        ..by_hand.clone()
    };
    let with = |shutter: Option<viewer_engine::Covering>| {
        let picture = Picture {
            shutter,
            ..plain.clone()
        };
        let page = film(
            Layout {
                text: false,
                ..Layout::default()
            },
            vec![picture],
        );
        let surface = page.paper().surface([100.0; 2]);
        let cell = page.on_page(0).next().unwrap().1;
        (draw(&page, 0, surface, &source, 100), cell)
    };
    let (plain, cell) = with(None);
    let (covered, _) = with(Some(of_file));
    let (by_hand, _) = with(Some(by_hand));
    // A square image in the middle of its cell.
    let side = cell.width.min(cell.height);
    let corner = [
        cell.x + (cell.width - side) / 2.0,
        cell.y + (cell.height - side) / 2.0,
    ];
    let area = |x: f64, y: f64, size: f64| Rect {
        x: corner[0] + x * side,
        y: corner[1] + y * side,
        width: size * side,
        height: size * side,
    };
    let (inside, beside) = (area(0.27, 0.27, 0.2), area(0.6, 0.27, 0.2));
    assert!(part(&plain, beside).iter().all(|p| *p == [255; 3]));
    for dots in [&covered, &by_hand] {
        assert!(part(dots, inside) == part(&plain, inside));
        assert!(part(dots, beside).iter().all(|p| *p == [0; 3]));
    }
    // Both are written in white at the bottom, the one set by hand with more words.
    let below = Rect {
        y: cell.y + 0.8 * cell.height,
        height: 0.2 * cell.height,
        ..cell
    };
    let light = |dots| part(dots, below).iter().filter(|p| p[0] > 200).count();
    let (long, short) = (light(&by_hand), light(&covered));
    assert!(short > 10 && long > short + 10, "{long} {short}");
}

#[test]
fn windows_are_one_picture_and_never_of_two_patients() {
    let mut source = Source::default();
    let of = |source: &mut Source, name: &str| {
        let mut picture = source.add(&unequal());
        let mut header = (*picture.header).clone();
        Arc::make_mut(&mut header.file).patient_name = Some(name.into());
        picture.header = Arc::new(header);
        picture
    };
    let mut pictures: Vec<_> = (0..3).map(|_| of(&mut source, "One")).collect();
    let layout = || Layout {
        grid: Grid::new(2, 2),
        gap: 1.0,
        ..Layout::default()
    };
    let film = Film::windows([200.0, 150.0], layout(), pictures.clone()).unwrap();
    assert_eq!(film.pages(), 1);
    let cells: Vec<Rect> = film.on_page(0).map(|p| p.1).collect();
    assert_eq!(cells.len(), 3);
    assert!((cells[0].width - 99.5).abs() < 1e-9 && cells[0].y == cells[1].y);
    assert!(cells[2].y > cells[0].bottom() && cells[2].bottom() < 150.0 - Film::BELOW + 1e-9);
    // Something of each image is drawn at its place.
    let surface = film.paper().surface([96.0; 2]);
    let dots = draw(&film, 0, surface, &source, 200);
    for cell in cells {
        let [x, y] = center(cell, &surface);
        assert_ne!(dots.at(x, y), [0; 3]);
    }
    pictures.push(of(&mut source, "Other"));
    let film = Film::windows([200.0, 150.0], layout(), pictures).unwrap();
    assert_eq!((film.pages(), film.on_page(1).count()), (2, 1));
}
