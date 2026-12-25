//! Which images make a thick slab.

use std::sync::Arc;

use viewer_engine::{CancelToken, FrameHeader, SlabFacts, SlabKind, thick_image};
use viewer_mpr::*;
use viewer_types::Pixels;

use crate::common::*;

fn headers(p: &Phantom) -> Vec<Arc<FrameHeader>> {
    (0..p.planes.len()).map(|i| Arc::new(p.head(i))).collect()
}

fn thick(heights: &[f64], mm: Option<f64>) -> Phantom {
    let mut p = Phantom::new([9, 8], axial(heights), ramp);
    p.header.slice_thickness = mm;
    p
}

fn ask(p: &Phantom, first: usize, wanted: usize) -> Result<SlabFacts, SlabError> {
    slab_facts(&headers(p), first, wanted, SlabKind::Max)
}

#[test]
fn thickness_is_from_face_to_face() {
    for step in [2.5, -2.5] {
        let p = thick(&even(12, step), Some(2.5));
        let f = ask(&p, 3, 4).unwrap();
        assert_eq!((f.images, f.wanted, f.gap, f.slant), (4, 4, None, None));
        assert!((f.thickness.unwrap() - 10.0).abs() < 1e-9);
        assert!((f.step.unwrap() - 2.5).abs() < 1e-9);
        assert_eq!(f.last, p.planes[6]);
    }
    // Overlapping images: 5 mm every 2.5 mm.
    let f = ask(&thick(&even(12, 2.5), Some(5.0)), 0, 5).unwrap();
    assert!((f.thickness.unwrap() - 15.0).abs() < 1e-9 && f.gap.is_none());
}

#[test]
fn the_end_of_the_series_is_told() {
    let p = thick(&even(12, 2.0), Some(2.0));
    let f = ask(&p, 9, 5).unwrap();
    assert!(f.is_short() && f.images == 3);
    assert!(f.text().contains("5 asked for"), "{}", f.text());
    let f = ask(&p, 11, 5).unwrap();
    assert_eq!((f.images, f.thickness), (1, Some(2.0)));
    assert_eq!(ask(&p, 12, 5), Err(SlabError::NoImage));
}

#[test]
fn parts_that_were_not_imaged_are_told_and_missing_images_refused() {
    let p = thick(&even(12, 6.0), Some(5.0));
    let f = ask(&p, 0, 3).unwrap();
    assert!((f.gap.unwrap() - 1.0).abs() < 1e-9);
    assert!((f.thickness.unwrap() - 17.0).abs() < 1e-9);

    // One image is missing between the fourth and the fifth.
    let heights = [0.0, 5.0, 10.0, 15.0, 25.0, 30.0, 35.0];
    let p = thick(&heights, Some(5.0));
    for (first, count) in [(1, 4), (2, 3), (3, 4)] {
        let e = ask(&p, first, count).unwrap_err();
        let stack = matches!(e, SlabError::Stack(BuildError::GapTooLarge { .. }));
        assert!(stack, "{first} {count} {e}");
    }
    // Two images alone are always even.
    let e = ask(&p, 3, 2).unwrap_err();
    assert!(
        e.to_string().starts_with("Images 4 and 5 are 10.00 mm"),
        "{e}"
    );
    assert!(ask(&p, 0, 4).is_ok() && ask(&p, 4, 3).is_ok());
    // Thinner images after thicker ones, and nothing is missing.
    let p = thick(&[0.0, 5.0, 10.0, 11.0, 12.0], Some(5.0));
    assert!(ask(&p, 1, 2).is_ok());
}

#[test]
fn images_that_do_not_belong_together_are_refused() {
    let base = || thick(&even(8, 2.0), Some(2.0));
    let mut p = base();
    p.adjust = Arc::new(|i, h| h.color = i == 4);
    assert_eq!(ask(&p, 2, 4), Err(BuildError::Color { frame: 4 }.into()));
    // The images outside of the slab may be what they like.
    assert!(ask(&p, 0, 4).is_ok());
    let mut p = base();
    p.adjust = Arc::new(|i, h| h.width += u32::from(i == 3));
    assert!(matches!(
        ask(&p, 2, 4),
        Err(SlabError::Stack(BuildError::Mixed { frame: 3, .. }))
    ));
    let mut p = base();
    p.adjust = Arc::new(|i, h| {
        if i == 3 {
            h.geometry = None;
        }
    });
    assert!(matches!(
        ask(&p, 2, 4),
        Err(SlabError::Stack(BuildError::NoGeometry { frame: 3 }))
    ));
    let mut p = base();
    p.adjust = Arc::new(|i, h| h.by_hand = i == 3);
    let by_hand = BuildError::ByHand { frame: 3 };
    assert_eq!(ask(&p, 2, 4), Err(by_hand.into()));
    // Two phases of the same slices, one after the other.
    let p = thick(&[0.0, 0.0, 2.0, 2.0], Some(2.0));
    assert!(matches!(
        ask(&p, 0, 4),
        Err(SlabError::Stack(BuildError::RepeatedPosition { .. }))
    ));
    let p = thick(&[0.0, 4.0, 2.0, 6.0], Some(2.0));
    assert_eq!(ask(&p, 0, 4), Err(SlabError::OutOfOrder));
}

#[test]
fn a_tilted_stack_says_so() {
    let mut p = thick(&even(6, 2.0), Some(2.0));
    for (i, plane) in p.planes.iter_mut().flatten().enumerate() {
        plane.origin[1] += i as f64 * 2.0 * 20.0_f64.to_radians().tan();
    }
    let f = ask(&p, 0, 5).unwrap();
    assert!((f.slant.unwrap() - 20.0).abs() < 1e-6);
    assert!((f.step.unwrap() - 2.0).abs() < 1e-9);
}

/// The mean of a field that is linear is its value in the middle.
#[test]
fn values_of_a_slab_equal_the_formula() {
    let p = thick(&even(12, 2.0), Some(2.0));
    let images: Vec<_> = (3..8).map(|i| Arc::new(p.image(i).unwrap())).collect();
    for kind in SlabKind::ALL {
        let facts = slab_facts(&headers(&p), 3, 5, kind).unwrap();
        let made = thick_image(&images, facts, &CancelToken::default()).unwrap();
        let Pixels::Gray(values) = &made.frame.pixels else {
            panic!("grey stays grey");
        };
        // The field grows with the height.
        let at = match kind {
            SlabKind::Mean => 5,
            SlabKind::Max => 7,
            SlabKind::Min => 3,
        };
        for (i, v) in values.iter().enumerate() {
            let [c, r] = [i % 9, i / 9].map(|v| v as f64);
            let expected = ramp(pixel(&p.planes[at].unwrap(), c, r));
            assert!((f64::from(*v) - expected).abs() < 1e-4);
        }
    }
}
