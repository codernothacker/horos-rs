//! What a page says about sizes and values that were set by hand is read back from its dots.

use crate::common::{Dots, Image, Source, draw};
use crate::{Film, Layout, Paper, Rect, Scaling, Typesetter};
use std::sync::Arc;
use viewer_engine::{
    CancelToken, FrameHeader, FrameMaker, FrameSource, Joined, JoinedHow, LoadError, LoadedFrame,
};
use viewer_types::FrameRef;

const DPI: f64 = 300.0;
const SIZE_BY_HAND: &str = "Size of the pixels calibrated by hand";
const VALUES_BY_HAND: &str = "Pixel values changed by hand";
const ONLY_AS_GOOD: &str = "True size only as good as the calibration by hand";
const IN_THE_PATIENT: &str = "True size: 1 mm on paper is 1 mm in the patient";
const AT_THE_DETECTOR: &str = "True size at the detector, not in the patient";
const NOT_TO_SCALE: &str = "Images are not to scale";

/// White on black, or black on white.
#[derive(Clone, Copy, PartialEq)]
enum On {
    Image,
    Paper,
}

/// Where a text of this font size in mm begins in this part of the page, in mm. Its letters have
/// to be there, and nothing between them.
fn find(dots: &Dots, area: Rect, text: &str, size: f64, on: On) -> Option<[f64; 2]> {
    let mask = Typesetter::default().mask(text, size * DPI / 25.4);
    let [w, h] = mask.size.map(|n| n as u32);
    let all = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
    let cover = |(x, y): (u32, u32)| mask.at(i64::from(x), i64::from(y));
    let letters: Vec<_> = all.clone().filter(|p| cover(*p) > 220).collect();
    let between: Vec<_> = all.filter(|p| cover(*p) == 0).step_by(3).collect();
    assert!(letters.len() > 100, "{text} has no letters");
    let ink = |x, y| (dots.at(x, y)[1] > 140) == (on == On::Image);
    let mostly = |points: &[(u32, u32)], [x0, y0]: [u32; 2], wanted| {
        let mut left = points.len() / 50;
        points.iter().all(|(x, y)| {
            let right = ink(x0 + x, y0 + y) == wanted;
            left = left.wrapping_sub(usize::from(!right && left > 0));
            right || left > 0
        })
    };
    let dot =
        |mm: f64, axis: usize| (mm * DPI / 25.4).min(f64::from(dots.surface.size[axis])) as u32;
    let columns = dot(area.x, 0)..dot(area.right(), 0).saturating_sub(w);
    let rows = dot(area.y, 1)..dot(area.bottom(), 1).saturating_sub(h);
    let places = rows.flat_map(|y| columns.clone().map(move |x| [x, y]));
    let mut places =
        places.filter(|at| mostly(&letters, *at, true) && mostly(&between, *at, false));
    let at = places.next()?;
    Some(at.map(|n| f64::from(n) * 25.4 / DPI))
}

/// The pixels of this image with another header.
#[derive(Debug)]
struct Made(FrameRef, Arc<FrameHeader>);

impl FrameMaker for Made {
    fn make(
        &self,
        source: &dyn FrameSource,
        cancel: &CancelToken,
    ) -> Result<LoadedFrame, LoadError> {
        let mut loaded = source.decode(&self.0, cancel)?;
        loaded.header = Arc::clone(&self.1);
        Ok(loaded)
    }
}

struct Page {
    film: Film,
    dots: Dots,
}

impl Page {
    fn of(image: &Image, scaling: Scaling) -> Self {
        Self::of_changed(image, scaling, |_| {})
    }

    fn of_changed(image: &Image, scaling: Scaling, change: fn(&mut FrameHeader)) -> Self {
        let mut source = Source::default();
        let mut picture = source.add(image);
        change(Arc::make_mut(&mut picture.header));
        let made = Made(picture.source.clone(), Arc::clone(&picture.header));
        picture.maker = Some(Arc::new(made));
        let layout = Layout {
            scaling,
            ..Layout::default()
        };
        let film = Film::new(Paper::new([210.0, 297.0]), layout, vec![picture]).unwrap();
        let dots = draw(&film, 0, film.paper().surface([DPI; 2]), &source, 500);
        Self { film, dots }
    }

    fn cell(&self) -> Rect {
        self.film.on_page(0).next().unwrap().1
    }

    /// The lowest part of the image, where the notes are.
    fn lowest(&self) -> Rect {
        let cell = self.cell();
        Rect {
            y: cell.bottom() - 30.0,
            height: 30.0,
            ..cell
        }
    }

    fn on_image(&self, text: &str) -> Option<[f64; 2]> {
        find(&self.dots, self.lowest(), text, 2.7, On::Image)
    }

    fn below(&self, text: &str) -> bool {
        let cell = self.cell();
        let area = Rect {
            y: cell.bottom(),
            height: 297.0 - cell.bottom(),
            ..cell
        };
        find(&self.dots, area, text, 3.0, On::Paper).is_some()
    }

    /// The white line above this height, in mm on paper.
    fn bar(&self, y: f64) -> f64 {
        let row = (y * DPI / 25.4) as u32;
        let light = |x| self.dots.at(x, row)[0] > 128;
        let cell = self.cell();
        let [from, to] = [cell.x + 0.5, cell.right() - 0.5].map(|x| (x * DPI / 25.4) as u32);
        (from..to).filter(|x| light(*x)).count() as f64 * 25.4 / DPI
    }
}

#[test]
fn a_size_by_hand_is_said_on_the_image_at_the_bar_and_below() {
    let by_hand = Image {
        spacing: Some([0.4, 0.4]),
        by_hand: true,
        ..Image::default()
    };
    let page = Page::of(&by_hand, Scaling::TrueSize);
    let cell = page.cell();
    let note = page.on_image(SIZE_BY_HAND).expect("no note");
    assert!(note[0] < cell.x + 3.0, "{note:?} in {cell:?}");
    assert!(page.on_image(VALUES_BY_HAND).is_none());
    // 50 mm is the longest round length in a third of the cell.
    assert!((150.0..300.0).contains(&cell.width), "{cell:?}");
    let label = "5 cm calibrated by hand";
    let at = page.on_image(label).expect("no text at the scale bar");
    assert!(at[0] > cell.x + cell.width / 2.0);
    let long = page.bar(cell.bottom() - 1.2 - 0.4 - 0.12);
    assert!((long - 50.0).abs() < 0.2, "{long}");
    assert!(page.below(ONLY_AS_GOOD));
    assert!(!page.below(IN_THE_PATIENT));

    // Not to scale it says so, and the bar says how long it is all the same.
    let page = Page::of(&by_hand, Scaling::Fit);
    assert!(page.on_image(SIZE_BY_HAND).is_some());
    assert!(page.below(NOT_TO_SCALE) && !page.below(ONLY_AS_GOOD));
    // 256 pixels of 0.4 mm fill the width: 20 mm are the longest in a third of 102.4 mm.
    let label = "2 cm calibrated by hand";
    assert!(page.on_image(label).is_some());
    let cell = page.cell();
    let wanted = 20.0 * cell.width.min(cell.height) / 102.4;
    let long = page.bar(cell.bottom() - 1.2 - 0.4 - 0.12);
    assert!((long - wanted).abs() < 0.2, "{long} for {wanted}");
}

#[test]
fn a_size_by_hand_at_the_detector_says_both() {
    let image = Image {
        spacing: Some([0.4, 0.4]),
        at_detector: true,
        by_hand: true,
        changed: true,
        ..Image::default()
    };
    let page = Page::of(&image, Scaling::TrueSize);
    let label = "5 cm at the detector, calibrated by hand";
    for text in [AT_THE_DETECTOR, SIZE_BY_HAND, VALUES_BY_HAND, label] {
        assert!(page.on_image(text).is_some(), "{text}");
    }
    assert!(page.below(ONLY_AS_GOOD));
}

#[test]
fn changed_values_are_said_also_without_the_other_texts() {
    let image = Image {
        changed: true,
        ..Image::default()
    };
    let page = Page::of(&image, Scaling::TrueSize);
    assert!(page.on_image(VALUES_BY_HAND).is_some());
    // Its size is that of the file.
    assert!(page.on_image(SIZE_BY_HAND).is_none());
    assert!(page.on_image("5 cm").is_some());
    assert!(page.on_image("5 cm calibrated by hand").is_none());
    assert!(page.below(IN_THE_PATIENT) && !page.below(ONLY_AS_GOOD));

    // Nobody can switch it off, and small images have it, too.
    let mut source = Source::default();
    let picture = source.add(&image);
    let layout = Layout {
        text: false,
        grid: viewer_engine::Grid::new(2, 3),
        ..Layout::default()
    };
    let film = Film::new(Paper::new([210.0, 297.0]), layout, vec![picture]).unwrap();
    let dots = draw(&film, 0, film.paper().surface([DPI; 2]), &source, 500);
    let cell = film.on_page(0).next().unwrap().1;
    let size = crate::cell::text_size(cell);
    assert!(find(&dots, cell, VALUES_BY_HAND, size, On::Image).is_some());

    let plain = Page::of(&Image::default(), Scaling::TrueSize);
    for text in [SIZE_BY_HAND, VALUES_BY_HAND, "5 cm calibrated by hand"] {
        assert!(plain.on_image(text).is_none(), "{text}");
    }
    assert!(plain.below(IN_THE_PATIENT));
}

#[test]
fn a_computed_picture_says_what_it_is_and_that_it_has_no_scale() {
    let image = Image {
        spacing: None,
        ..Image::default()
    };
    let page = Page::of_changed(&image, Scaling::TrueSize, |header| {
        header.joined = Some(Joined {
            how: JoinedHow::Computed,
            words: "Computed: 3D picture".into(),
        });
    });
    assert!(page.on_image("Computed: 3D picture").is_some());
    assert!(
        page.on_image("Not to scale: no single scale in it")
            .is_some()
    );
    assert!(page.below(NOT_TO_SCALE) && !page.below(IN_THE_PATIENT));
}
