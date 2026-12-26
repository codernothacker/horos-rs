//! True size on a monitor. The monitors are real ones by their data sheets.

use viewer_engine::{
    Cable, FrameHeader, MonitorDoubt, NoTrueSize, Reported, RulerDoubt, pixel_by_ruler,
    pixel_of_monitor, true_scale,
};

fn monitor(mm: [f64; 2], native: [u32; 2]) -> Reported {
    Reported {
        mm,
        native,
        cable: Cable::Direct,
        copies: 1,
    }
}

#[test]
fn monitors_that_can_be_believed() {
    // Data sheets: pixel pitch 0.311, 0.2331, 0.2115 and 0.1725 mm.
    for (mm, native, pitch) in [
        ([596.7, 335.7], [1920, 1080], 0.311),
        ([596.7, 335.7], [2560, 1440], 0.2331),
        ([324.9, 433.2], [1536, 2048], 0.2115),
        ([345.0, 194.0], [2000, 1125], 0.1725),
    ] {
        let found = pixel_of_monitor(Some(&monitor(mm, native)), native).unwrap();
        assert!((found / pitch - 1.0).abs() < 0.002, "{found} for {pitch}");
    }
    let m = monitor([600.0, 340.0], [3840, 2160]);
    // Turned it is the same monitor.
    assert_eq!(pixel_of_monitor(Some(&m), [2160, 3840]), Ok(0.15625));
}

#[test]
fn reports_that_nobody_should_believe() {
    let hd = [1920, 1080];
    let good = monitor([600.0, 340.0], hd);
    let doubt = |r: Reported| pixel_of_monitor(Some(&r), hd).unwrap_err();
    assert_eq!(pixel_of_monitor(None, hd), Err(MonitorDoubt::Silent));
    assert_eq!(doubt(monitor([0.0, 0.0], hd)), MonitorDoubt::Silent);
    // A shape in the place of the size, a size of another shape, and one of a wall.
    for mm in [[160.0, 90.0], [600.0, 600.0], [16.0, 9.0], [7000.0, 3950.0]] {
        assert_eq!(doubt(monitor(mm, hd)), MonitorDoubt::Implausible, "{mm:?}");
    }
    for cable in [Cable::Indirect, Cable::Special] {
        assert_eq!(doubt(Reported { cable, ..good }), MonitorDoubt::NoPanel);
    }
    assert_eq!(doubt(Reported { copies: 2, ..good }), MonitorDoubt::Copies);
    // In a frame, or as large as the monitor: nobody can tell.
    for pixels in [[1280, 720], [1280, 1024], [0, 0]] {
        let found = pixel_of_monitor(Some(&good), pixels);
        assert_eq!(found, Err(MonitorDoubt::OtherResolution));
    }
}

#[test]
fn a_ruler_on_the_screen() {
    assert_eq!(pixel_by_ruler(600.0, [150.0, 150.0]), Ok(0.25));
    let found = pixel_by_ruler(600.0, [150.0, 151.0]).unwrap();
    assert!((found - 150.5 / 600.0).abs() < 1e-12);
    for (mm, doubt) in [
        ([0.0, 150.0], RulerDoubt::Missing),
        ([f64::NAN, 150.0], RulerDoubt::Missing),
        ([150.0, 160.0], RulerDoubt::Stretched),
        // In centimetres.
        ([15.0, 15.0], RulerDoubt::Implausible),
    ] {
        assert_eq!(pixel_by_ruler(600.0, mm), Err(doubt), "{mm:?}");
    }
}

#[test]
fn only_images_with_a_size_in_the_patient() {
    let header = FrameHeader {
        // Columns, then rows.
        pixel_spacing: Some([0.5, 0.8]),
        ..FrameHeader::default()
    };
    assert_eq!(true_scale(&header, 0.25), Ok(2.0));
    let projection = FrameHeader {
        spacing_at_detector: true,
        ..header.clone()
    };
    assert_eq!(true_scale(&projection, 0.25), Err(NoTrueSize::AtDetector));
    let without = FrameHeader::default();
    assert_eq!(true_scale(&without, 0.25), Err(NoTrueSize::NoPixelSize));
}
