//! Thick images against values that are worked out here.

use std::sync::Arc;

use viewer_engine::*;
use viewer_types::{Frame, Pixels, VoiFunction, Window};

fn image(values: Vec<f32>, width: u32) -> Arc<LoadedFrame> {
    let height = values.len() as u32 / width;
    let frame = Frame {
        width,
        height,
        pixels: Pixels::Gray(values.into()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: Some(Window {
            center: 40.0,
            width: 400.0,
        }),
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    let header = FrameHeader {
        width,
        height,
        slice_thickness: Some(2.0),
        suv_factor: Some(0.5),
        ..FrameHeader::default()
    };
    Arc::new(LoadedFrame::new(frame, Arc::new(header)))
}

fn facts(kind: SlabKind, images: usize) -> SlabFacts {
    SlabFacts {
        kind,
        images,
        wanted: images,
        step: Some(2.0),
        thickness: Some(2.0 * images as f64),
        gap: None,
        slant: None,
        last: None,
    }
}

fn values(frame: &LoadedFrame) -> &[f32] {
    match &frame.frame.pixels {
        Pixels::Gray(v) => v,
        Pixels::Rgba8(_) => panic!("grey stays grey"),
    }
}

/// Large enough for several blocks, and not a multiple of one.
#[test]
fn every_value_is_that_of_the_formula() {
    let size = 211 * 307;
    let value = |i: usize, k: usize| ((i * 7919 + k * 104_729) % 4001) as f32 - 1000.5;
    let one = |k| image((0..size).map(|i| value(i, k)).collect(), 211);
    let images: Vec<_> = (0..7).map(one).collect();
    for kind in SlabKind::ALL {
        let made = thick_image(&images, facts(kind, 7), &CancelToken::default()).unwrap();
        for (i, v) in values(&made).iter().enumerate() {
            let all = (0..7).map(|k| f64::from(value(i, k)));
            let expected = match kind {
                SlabKind::Mean => all.sum::<f64>() / 7.0,
                SlabKind::Max => all.fold(f64::MIN, f64::max),
                SlabKind::Min => all.fold(f64::MAX, f64::min),
            };
            assert_eq!(*v, expected as f32, "{kind:?} {i}");
        }
        let range = values(&made)
            .iter()
            .fold([f32::MAX, f32::MIN], |r, v| [r[0].min(*v), r[1].max(*v)]);
        assert_eq!(made.range, Some(range));
        assert_eq!(made.header.slab, Some(facts(kind, 7)));
        assert_eq!(made.header.slice_thickness, Some(14.0));
        assert_eq!(made.header.suv_factor, Some(0.5));
        assert_eq!(made.frame.default_window.unwrap().width, 400.0);
    }
}

#[test]
fn what_is_unknown_in_one_image_is_unknown_in_the_slab() {
    let a = image(vec![1.0, f32::NAN, 3.0, 4.0], 2);
    let b = image(vec![f32::NAN, 2.0, 5.0, -4.0], 2);
    for kind in SlabKind::ALL {
        let images = [Arc::clone(&a), Arc::clone(&b)];
        let made = thick_image(&images, facts(kind, 2), &CancelToken::default()).unwrap();
        let v = values(&made);
        assert!(v[0].is_nan() && v[1].is_nan(), "{kind:?} {v:?}");
        assert!(!v[2].is_nan());
    }
}

#[test]
fn images_that_differ_are_refused() {
    let token = CancelToken::default();
    let a = image(vec![1.0; 6], 2);
    let make = |other: LoadedFrame| {
        let images = [Arc::clone(&a), Arc::new(other)];
        thick_image(&images, facts(SlabKind::Max, 2), &token)
    };
    assert!(make(LoadedFrame::clone(&image(vec![1.0; 6], 3))).is_err());
    let mut inverted = LoadedFrame::clone(&a);
    inverted.frame.inverted = true;
    assert!(make(inverted).is_err());
    let mut colour = LoadedFrame::clone(&a);
    colour.frame.pixels = Pixels::Rgba8(vec![0; 24].into());
    assert!(make(colour).is_err());
    assert!(thick_image(&[], facts(SlabKind::Max, 0), &token).is_err());
    token.cancel();
    let same = [Arc::clone(&a)];
    let made = thick_image(&same, facts(SlabKind::Max, 1), &token);
    assert_eq!(made.err(), Some(LoadError::Cancelled));
}

#[test]
fn the_factor_to_suv_is_only_kept_when_it_is_common() {
    let a = image(vec![1.0; 4], 2);
    let mut b = LoadedFrame::clone(&a);
    b.header = Arc::new(FrameHeader {
        suv_factor: Some(0.6),
        ..FrameHeader::clone(&a.header)
    });
    let images = [a, Arc::new(b)];
    let made = thick_image(&images, facts(SlabKind::Mean, 2), &CancelToken::default());
    assert_eq!(made.unwrap().header.suv_factor, None);
}

#[test]
fn the_text_says_kind_and_thickness_and_what_is_missing() {
    let mut f = facts(SlabKind::Max, 5);
    assert_eq!(f.text(), "MIP of 5 images, 10.00 mm");
    f.wanted = 8;
    f.gap = Some(0.5);
    assert_eq!(
        f.text(),
        "MIP of 5 images, 10.00 mm: the series ends, 8 asked for, 0.50 mm between images not \
         imaged"
    );
    let mut f = facts(SlabKind::Mean, 3);
    f.thickness = None;
    assert_eq!(
        f.text(),
        "Mean of 3 images, 4.00 mm: between the outer middles, as the thickness is not known"
    );
}
