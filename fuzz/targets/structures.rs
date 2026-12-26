//! `viewer_roi_store::rtstruct`: the contours of RT Structure Sets, and the images they go
//! onto. The images are those that the seeds name, once with these UIDs and once with others.
#![no_main]

use std::sync::LazyLock;
use viewer_roi::Spacing;
use viewer_roi_store::rtstruct::{Slice, place, read_structures};
use viewer_types::PlaneGeometry;

static SLICES: LazyLock<Vec<Slice>> = LazyLock::new(|| {
    let slice = |i: u32| Slice {
        sop_instance_uid: format!("2.25.77.{}", 10 + i % 12),
        series_instance_uid: format!("2.25.1000.{}", i / 12),
        frame_of_reference_uid: (i % 5 != 4).then(|| "2.25.1001".into()),
        frame: i % 3,
        geometry: (i % 7 != 6).then(|| PlaneGeometry {
            origin: [-100.5, -90.25, 10.0 + f64::from(i % 12)],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 0.8, 0.6],
            col_spacing: 0.75,
            row_spacing: 0.5,
        }),
        slice_thickness: Some(2.5),
        patient: Default::default(),
    };
    (0..36).map(slice).collect()
});

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Ok(mut set) = read_structures(data.to_vec()) else { return };
    let _ = place(&set, &SLICES);
    // As if the images were of the same patient.
    set.patient = Default::default();
    let placed = place(&set, &SLICES);
    for (why, _) in &placed.left_out {
        let _ = why.to_string();
    }
    for on in placed.on.iter().take(20) {
        assert!(on.slice < SLICES.len() && on.structure < set.structures.len());
        let _ = on.contours.area(Spacing::millimetres(0.75, 0.5).unwrap());
        assert_eq!(on.contours.holes().len(), on.contours.closed.len());
        let _ = on.contours.mask(64, 48);
    }
});
