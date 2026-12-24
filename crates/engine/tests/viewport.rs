//! Viewport state: windowing, view changes and undo.

mod common;

use std::f64::consts::{FRAC_PI_2, PI};

use common::*;
use viewer_engine::*;
use viewer_types::{VoiFunction, Window};

const SIZE: [f64; 2] = [800.0, 600.0];

fn viewport() -> Viewport {
    let mut v = Viewport::new(10, SIZE);
    v.set_image(image([100, 80]));
    v
}

fn window(v: &Viewport) -> Window {
    v.windowing().unwrap().window
}

#[test]
fn view_matches_the_render_crate() {
    // Values from the tests of viewer_render::ViewTransform.
    let mut v = ViewTransform {
        center: [50.0, 50.0],
        zoom: 1.0,
        rotation: FRAC_PI_2,
        flip_h: false,
        flip_v: false,
        pixel_aspect: 1.0,
    };
    close2(v.pixel_to_screen(SIZE).apply([51.0, 50.0]), [400.0, 301.0]);
    v.flip_h = true;
    close2(v.pixel_to_screen(SIZE).apply([51.0, 50.0]), [400.0, 299.0]);
    v.pixel_aspect = 3.0;
    close(v.fit_zoom([100, 100], SIZE), 800.0 / 300.0);
}

#[test]
fn random_views_round_trip() {
    let mut random = Random::new(3);
    for _ in 0..1000 {
        let v = ViewTransform {
            center: [random.range(-50.0, 500.0), random.range(-50.0, 500.0)],
            zoom: random.range(0.05, 20.0),
            rotation: random.range(-10.0, 10.0),
            flip_h: random.flag(),
            flip_v: random.flag(),
            pixel_aspect: random.range(0.3, 3.0),
        };
        let p = [random.range(-100.0, 600.0), random.range(-100.0, 600.0)];
        let s = v.pixel_to_screen(SIZE).apply(p);
        close2(v.screen_to_pixel(SIZE).apply(s), p);
        close2(v.pixel_to_screen(SIZE).apply(v.center), [400.0, 300.0]);
    }
}

#[test]
fn default_window_comes_from_the_file_or_the_range() {
    let mut v = viewport();
    assert_eq!(window(&v).center, 40.0);
    // It stays while scrolling, unless each frame is to have its own.
    let mut other = image([100, 80]);
    other.window = Some(Window {
        center: 500.0,
        width: 50.0,
    });
    v.set_image(other);
    assert_eq!(window(&v).center, 40.0);
    v.apply(Command::SetWindow(WindowChoice::PerFrame));
    assert_eq!(window(&v).center, 500.0);
    v.apply(Command::SetWindow(WindowChoice::AutoRange));
    let w = window(&v);
    assert_eq!((w.linear(-1000.0), w.linear(3000.0)), (0.0, 1.0));
    assert!(w.linear(-999.0) > 0.0 && w.linear(2999.0) < 1.0);

    // Not from a range that a hot pixel has spoiled, but "all values" are all.
    let mut v = Viewport::new(1, SIZE);
    let mut hot = image([10, 10]);
    (hot.window, hot.range) = (None, Some([0.0, 5000.0]));
    hot.usual = Some([0.0, 60.0]);
    v.set_image(hot);
    assert_eq!(window(&v).linear(60.0), 1.0);
    v.apply(Command::SetWindow(WindowChoice::AutoRange));
    assert_eq!(window(&v).linear(5000.0), 1.0);
    assert!(window(&v).linear(60.0) < 0.1);

    // A blank first slice does not set the window for the series.
    let mut v = Viewport::new(2, SIZE);
    let mut blank = image([10, 10]);
    blank.window = None;
    blank.range = Some([0.0, 0.0]);
    v.set_image(blank);
    blank.range = Some([0.0, 100.0]);
    v.set_image(blank);
    assert_eq!(window(&v).linear(100.0), 1.0);
    assert_eq!(window(&v).linear(0.0), 0.0);
}

#[test]
fn a_file_with_only_a_voi_lut_opens_with_it() {
    let mut lut = image([10, 10]);
    lut.window = None;
    lut.function = VoiFunction::Lut;
    lut.lut_range = Some([-5.0, 250.0]);
    let mut v = Viewport::new(3, SIZE);
    v.set_image(lut);
    let function = |v: &Viewport| v.windowing().unwrap().function;
    assert_eq!(function(&v), VoiFunction::Lut);

    // A frame without a LUT, later in the series, gets its own window.
    v.set_image(image([10, 10]));
    assert_eq!(function(&v), VoiFunction::Linear);
    assert_eq!(window(&v).center, 40.0);
    v.set_image(lut);
    assert_eq!(function(&v), VoiFunction::Lut);

    // Dragging goes on from a window over the inputs of the LUT.
    assert!(v.apply(Command::DragWindow { dx: 0.0, dy: -1.0 }));
    assert_eq!(function(&v), VoiFunction::Linear);
    assert!((window(&v).width - 256.0).abs() < 1e-9);
    // A step moves the level by 1/80 of the width.
    assert!((window(&v).center - (123.0 + 256.0 / 80.0)).abs() < 1e-9);
}

#[test]
fn colour_has_no_window() {
    let mut v = viewport();
    let mut color = image([100, 80]);
    color.range = None;
    v.set_image(color);
    assert_eq!(v.windowing(), None);
    assert!(!v.apply(Command::DragWindow { dx: 5.0, dy: 5.0 }));
}

#[test]
fn exact_window_shows_the_same() {
    let linear = Windowing {
        window: Window {
            center: 40.0,
            width: 400.0,
        },
        function: VoiFunction::Linear,
    };
    let exact = linear.to_exact();
    for x in -300..400 {
        let x = f64::from(x) * 0.7;
        let a = linear.window.apply(linear.function, x).unwrap();
        close(a, exact.window.apply(exact.function, x).unwrap());
    }
}

#[test]
fn dragging_scales_with_the_width() {
    let mut v = viewport();
    v.apply(Command::DragWindow { dx: 0.0, dy: -8.0 });
    // Up raises the level, by a tenth of the width in 8 points.
    close(window(&v).center, 80.0);
    v.apply(Command::DragWindow { dx: 1.0, dy: 0.0 });
    assert!((window(&v).width - 405.0).abs() < 0.1);
    v.apply(Command::DragWindow { dx: -1.0, dy: 0.0 });
    close(window(&v).width, 400.0);

    // In SUV, one point moves the level by a fraction.
    let mut v = Viewport::new(1, SIZE);
    let mut pet = image([100, 80]);
    pet.window = Some(Window {
        center: 2.5,
        width: 5.0,
    });
    pet.function = VoiFunction::LinearExact;
    pet.range = Some([0.0, 20.0]);
    pet.fractional = true;
    v.set_image(pet);
    v.apply(Command::DragWindow { dx: 0.0, dy: -1.0 });
    close(window(&v).center, 2.5625);
    v.apply(Command::DragWindow {
        dx: -10_000.0,
        dy: 0.0,
    });
    let narrow = v.windowing().unwrap();
    assert!(narrow.window.width > 0.0 && narrow.window.width < 0.01);
    assert_eq!(narrow.function, VoiFunction::LinearExact);
    // It is still possible to get out again.
    v.apply(Command::DragWindow { dx: 800.0, dy: 0.0 });
    assert!(window(&v).width > 0.2);
}

#[test]
fn whole_number_windows_are_never_narrower_than_one() {
    let mut v = viewport();
    v.apply(Command::DragWindow {
        dx: -5000.0,
        dy: 0.0,
    });
    assert_eq!(window(&v).width, 1.0);
    v.apply(Command::SetWindowValues(Window {
        center: 1.0,
        width: 0.5,
    }));
    assert_eq!(v.windowing().unwrap().function, VoiFunction::LinearExact);
}

#[test]
fn fit_follows_the_viewport_and_rotation() {
    let mut v = viewport();
    close(v.view().unwrap().zoom, 7.5);
    v.resize([400.0, 600.0]);
    close(v.view().unwrap().zoom, 4.0);
    v.apply(Command::Rotate(FRAC_PI_2));
    close(v.view().unwrap().zoom, 5.0);
}

#[test]
fn pan_and_zoom_track_the_pointer() {
    let mut random = Random::new(4);
    for _ in 0..200 {
        let mut v = viewport();
        v.apply(Command::SetRotation(random.range(0.0, 6.0)));
        if random.flag() {
            v.apply(Command::FlipHorizontal);
        }
        let p = v.screen_to_pixel([120.0, 80.0]).unwrap();
        v.apply(Command::Pan {
            dx: 33.0,
            dy: -12.0,
        });
        close2(v.pixel_to_screen(p).unwrap(), [153.0, 68.0]);
        v.apply(Command::ZoomAbout {
            factor: random.range(0.2, 4.0),
            anchor: [153.0, 68.0],
        });
        close2(v.pixel_to_screen(p).unwrap(), [153.0, 68.0]);
    }
}

#[test]
fn flips_mirror_the_screen_also_when_rotated() {
    let mut random = Random::new(5);
    for _ in 0..200 {
        let mut v = viewport();
        v.apply(Command::SetRotation(random.range(0.0, 6.0)));
        v.apply(Command::Pan { dx: 20.0, dy: 7.0 });
        let p = [random.range(0.0, 99.0), random.range(0.0, 79.0)];
        let before = v.pixel_to_screen(p).unwrap();
        let start = v.view().unwrap();
        v.apply(Command::FlipHorizontal);
        close2(
            v.pixel_to_screen(p).unwrap(),
            [800.0 - before[0], before[1]],
        );
        v.apply(Command::FlipVertical);
        let both = [800.0 - before[0], 600.0 - before[1]];
        close2(v.pixel_to_screen(p).unwrap(), both);
        v.apply(Command::FlipHorizontal);
        v.apply(Command::FlipVertical);
        close(v.view().unwrap().rotation, start.rotation);
    }
}

#[test]
fn another_matrix_keeps_the_same_part_in_view() {
    let mut v = viewport();
    v.apply(Command::SetZoom(Zoom::Scale(4.0)));
    v.apply(Command::Pan { dx: 40.0, dy: 40.0 });
    let edge = v.pixel_to_screen([-0.5, -0.5]).unwrap();
    let corner = v.pixel_to_screen([99.5, 79.5]).unwrap();
    v.set_image(image([200, 160]));
    close2(v.pixel_to_screen([-0.5, -0.5]).unwrap(), edge);
    close2(v.pixel_to_screen([199.5, 159.5]).unwrap(), corner);
}

#[test]
fn undo_and_redo() {
    let mut v = viewport();
    let start = v.state().clone();
    assert!(!v.undo());
    v.apply(Command::ToggleInvert);
    v.begin_gesture();
    for _ in 0..20 {
        v.apply(Command::DragWindow { dx: 3.0, dy: 1.0 });
    }
    v.end_gesture();
    v.apply(Command::GoTo(5));
    let end = v.state().clone();
    // The drag is one step, and the frame is not part of the history.
    assert!(v.undo());
    assert!(v.state().invert);
    assert_eq!(v.state().window, WindowChoice::Default);
    assert_eq!(v.state().frame, 5);
    assert!(v.undo());
    assert_eq!(v.state().invert, start.invert);
    assert!(!v.undo() && v.can_redo());
    assert!(v.redo() && v.redo() && !v.redo());
    assert_eq!(*v.state(), end);
    // A new change ends the redo history.
    v.undo();
    v.apply(Command::SetClut(Clut::Named("Hot".into())));
    assert!(!v.can_redo());
}

#[test]
fn random_commands_undo_completely() {
    let mut random = Random::new(6);
    let mut v = viewport();
    let mut states = vec![v.state().clone()];
    for _ in 0..60 {
        let command = match random.range(0.0, 8.0) as u32 {
            0 => Command::FlipHorizontal,
            1 => Command::FlipVertical,
            2 => Command::Rotate(random.range(-PI, PI)),
            3 => Command::Pan {
                dx: random.range(-50.0, 50.0),
                dy: random.range(-50.0, 50.0),
            },
            4 => Command::ZoomAbout {
                factor: random.range(0.5, 2.0),
                anchor: [100.0, 100.0],
            },
            5 => Command::ToggleInvert,
            6 => Command::Reset,
            _ => Command::DragWindow {
                dx: random.range(-9.0, 9.0),
                dy: random.range(-9.0, 9.0),
            },
        };
        if v.apply(command) {
            states.push(v.state().clone());
        }
    }
    for expected in states.iter().rev().skip(1) {
        assert!(v.undo());
        assert_eq!(v.state(), expected);
    }
    assert!(!v.undo());
    for expected in &states[1..] {
        assert!(v.redo());
        assert_eq!(v.state(), expected);
    }
}

#[test]
fn bad_values_and_ends_of_the_series() {
    let mut v = viewport();
    for command in [
        Command::Rotate(f64::NAN),
        Command::SetZoom(Zoom::Scale(0.0)),
        Command::Pan {
            dx: f64::INFINITY,
            dy: 0.0,
        },
        Command::ZoomAbout {
            factor: -1.0,
            anchor: [0.0; 2],
        },
        Command::SetWindowValues(Window {
            center: f64::NAN,
            width: 1.0,
        }),
        Command::Scroll(-1),
        Command::SetInvert(false),
    ] {
        assert!(!v.apply(command.clone()), "{command:?}");
    }
    assert!(!v.can_undo());
    assert!(v.apply(Command::Scroll(i64::MAX)));
    assert_eq!(v.state().frame, 9);
    assert!(v.apply(Command::Scroll(i64::MIN)));
    assert!(v.apply(Command::GoTo(99)));
    assert_eq!(v.state().frame, 9);
    v.apply(Command::ToggleInvert);
    v.apply(Command::Reset);
    assert_eq!(v.state().frame, 9);
    assert!(!v.state().invert);
    let mut none = Viewport::new(0, SIZE);
    assert!(!none.apply(Command::GoTo(3)));
    assert!(!none.apply(Command::Pan { dx: 1.0, dy: 1.0 }));
    assert_eq!(none.view(), None);
}

#[test]
fn added_images_change_numbers_only() {
    let mut v = Viewport::new(3, [512.0; 2]);
    v.apply(Command::GoTo(1));
    v.apply(Command::ToggleInvert);
    v.apply(Command::GoTo(2));
    // Two images come before the old ones, and one between each of them.
    v.renumber(7, |i| 2 + 2 * i);
    assert_eq!((v.frame_count(), v.state().frame), (7, 6));
    assert!(v.state().invert);
    assert!(v.undo());
    assert!(!v.state().invert);
    v.renumber(1, |i| i);
    assert_eq!(v.state().frame, 0);
}

#[test]
fn an_image_is_fitted_into_what_is_free() {
    let mut v = viewer_engine::Viewport::new(1, [1000.0, 600.0]);
    v.set_image(image([100, 100]));
    v.set_margins([200.0, 50.0, 0.0, 150.0]);
    let at = |v: &viewer_engine::Viewport, pixel| v.pixel_to_screen(pixel).unwrap();
    let near = |a: [f64; 2], b: [f64; 2]| {
        assert!(
            (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9,
            "{a:?} {b:?}"
        );
    };
    // 800 x 400 are free, their middle is at 600, 250.
    assert_eq!(v.view().unwrap().zoom, 4.0);
    near(at(&v, [49.5, 49.5]), [600.0, 250.0]);
    for turn in [Command::Rotate(0.7), Command::FlipHorizontal] {
        v.apply(turn);
        near(at(&v, [49.5, 49.5]), [600.0, 250.0]);
    }
    // The point below the pointer stays there, and the image goes where the hand goes.
    let under = v.screen_to_pixel([300.0, 100.0]).unwrap();
    v.apply(Command::ZoomAbout {
        factor: 3.0,
        anchor: [300.0, 100.0],
    });
    near(at(&v, under), [300.0, 100.0]);
    v.apply(Command::Pan { dx: 40.0, dy: -7.0 });
    near(at(&v, under), [340.0, 93.0]);
    // Controls that go away do not change what is in the middle.
    let middle = v.screen_to_pixel([600.0, 250.0]).unwrap();
    v.set_margins([0.0; 4]);
    near(at(&v, middle), [500.0, 300.0]);
    // Without room there are none.
    v.set_margins([600.0, 0.0, 600.0, 0.0]);
    near(at(&v, middle), [500.0, 300.0]);
}
