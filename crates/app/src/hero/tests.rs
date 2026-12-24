//! With made-up patients whose images have the shape of a body. Those in 3D need an adapter.

use super::*;
use crate::testing::{app, make_test_data, with_data};
use make_test_data::body as data;
use std::path::Path;
use std::time::{Duration, Instant};

pub struct Setup {
    _program: crate::testing::Program,
    pub library: Library,
    folder: tempfile::TempDir,
}

pub fn setup() -> Setup {
    let folder = tempfile::tempdir().unwrap();
    let mut program = with_data(folder.path(), data::STUDIES, data::make);
    let library = app(&mut program).with_features(|_, cx| cx.services.library.clone());
    Setup {
        _program: program,
        library: library.unwrap(),
        folder,
    }
}

impl Setup {
    fn study(&self, number: u32) -> (StudyId, Vec<SeriesRow>) {
        let uid = format!("2.25.301794261948172.{number}");
        let study = self.library.studies_by_study_instance_uid(&uid).unwrap()[0].id;
        (study, self.library.series(study).unwrap())
    }

    fn kept(&self) -> usize {
        let shards = self
            .folder
            .path()
            .join("library/thumbs")
            .read_dir()
            .unwrap();
        let files = shards.flat_map(|s| s.unwrap().path().read_dir().unwrap());
        let large = |f: std::io::Result<std::fs::DirEntry>| {
            f.unwrap().file_name().to_string_lossy().contains("-large-")
        };
        files.filter(|_| true).map(large).filter(|l| *l).count()
    }
}

/// Asks as frames do until there is nothing more to do.
fn settle(heroes: &mut Heroes, s: &Setup, study: u32, quiet: bool) -> Vec<Kind> {
    let (study, series) = s.study(study);
    let ctx = egui::Context::default();
    let started = Instant::now();
    let mut kinds = Vec::new();
    loop {
        if let Seen::Picture(hero) = heroes.get(&ctx, &s.library, study, &series, quiet)
            && kinds.last() != Some(&hero.kind)
        {
            kinds.push(hero.kind);
        }
        if !heroes.is_busy() {
            return kinds;
        }
        assert!(started.elapsed() < Duration::from_secs(150), "{kinds:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn device() -> Option<(
    wgpu::Device,
    wgpu::Queue,
    std::sync::MutexGuard<'static, ()>,
)> {
    let guard = crate::tasks::lock(&crate::testing::GPU);
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let options = wgpu::RequestAdapterOptions::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&options)) else {
        assert!(
            std::env::var_os("VIEWER_REQUIRE_GPU").is_none_or(|v| v != "1"),
            "VIEWER_REQUIRE_GPU=1, but there is no adapter"
        );
        eprintln!("SKIPPED: no adapter on this machine");
        return None;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    Some((device, queue, guard))
}

pub fn save(name: &str, picture: &Thumbnail) {
    let Some(folder) = std::env::var_os("PICTURES") else {
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let file = std::fs::File::create(Path::new(&folder).join(format!("{name}.png"))).unwrap();
    let mut encoder = png::Encoder::new(file, picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&picture.rgba).unwrap();
}

#[test]
fn a_body_is_drawn_kept_and_deleted_with_its_images() {
    let Some((device, queue, _guard)) = device() else {
        return;
    };
    let s = setup();
    let mut heroes = Heroes::default();
    heroes.set_gpu(Some((device.clone(), queue.clone())));
    let (study, series) = s.study(9000);
    let best = body::candidates(&series)[0];
    assert_eq!(best.description, "Soft tissue");

    // Images are being read: no work in 3D, but a picture.
    let images = settle(&mut heroes, &s, 9000, false);
    assert_eq!(images, [Kind::Image(91, 180)]);
    assert_eq!(s.kept(), 0);
    let kinds = settle(&mut heroes, &s, 9000, true);
    assert_eq!(kinds, [Kind::Image(91, 180), Kind::Body]);
    assert_eq!(s.kept(), 1);

    let Some(LargePicture::Picture(picture)) = s.library.large_picture(best.id, VERSION).unwrap()
    else {
        panic!("it is kept");
    };
    save("hero", &picture);
    let [w, h] = body::SIZE.map(|n| n as usize);
    assert_eq!((picture.width as usize, picture.height as usize), (w, h));
    let pixels = picture.rgba.as_chunks::<4>().0;
    // Nothing beside the body, much in the middle, and all sides are reached.
    for corner in [0, w - 1, (h - 1) * w, h * w - 1] {
        assert_eq!(pixels[corner], [0; 4], "{corner}");
    }
    let solid = pixels.iter().filter(|p| p[3] > 200).count();
    assert!((w * h / 10..w * h * 9 / 10).contains(&solid), "{solid}");
    let ends = [
        pixels.iter().position(|p| p[3] > 100).unwrap() / w,
        h - 1 - pixels.iter().rposition(|p| p[3] > 100).unwrap() / w,
    ];
    assert!(ends.iter().all(|e| *e < h / 8), "{ends:?}");
    // Colours are never brighter than what is there.
    assert!(pixels.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));

    // Another start of the program without such a device shows it all the same.
    let mut other = Heroes::default();
    assert_eq!(settle(&mut other, &s, 9000, true), [Kind::Body]);

    // The bony spine of a series of five images is none, and is not tried again.
    assert_eq!(settle(&mut heroes, &s, 9012, true), [Kind::Image(3, 5)]);

    s.library.delete_studies(&[study]).unwrap();
    assert_eq!(s.kept(), 0);
}

/// The images of a series may begin at the head or at the feet, as their numbers do.
#[test]
fn sides_are_right_whatever_the_order_of_the_images_is() {
    let Some((device, queue, _guard)) = device() else {
        return;
    };
    let s = setup();
    let (_, series) = s.study(9000);
    let up = s.library.frames(body::candidates(&series)[0].id).unwrap();
    let down: Vec<_> = up.iter().rev().cloned().collect();
    let gpu = body::Gpu::new(device, queue);
    let stop = Stop::default();
    let pictures = [up, down].map(|frames| {
        let model = body::read(frames, &stop).unwrap_or_else(|_| panic!("a volume"));
        body::draw(model, &gpu, &stop).unwrap_or_else(|_| panic!("a picture"))
    });
    for picture in &pictures {
        let (w, h) = (picture.width as usize, picture.height as usize);
        let pixels = picture.rgba.as_chunks::<4>().0;
        let red = |p: &[u8; 4]| p[3] > 200 && p[0] > 100 && p[0] > 2 * p[2];
        let bone = |p: &[u8; 4]| p[3] > 200 && p[2] > 90;
        // The middle and the width of what is so between two heights.
        let across = |from: usize, to: usize, is: &dyn Fn(&[u8; 4]) -> bool| {
            let rows = &pixels[from * h / 100 * w..to * h / 100 * w];
            let at = rows
                .iter()
                .enumerate()
                .filter(|(_, p)| is(p))
                .map(|(i, _)| i % w);
            let at: Vec<usize> = at.collect();
            assert!(at.len() > 100, "{from} to {to}: {}", at.len());
            let ends = (at.iter().min().unwrap(), at.iter().max().unwrap());
            (at.iter().sum::<usize>() / at.len(), ends.1 - ends.0)
        };
        // The aorta goes down at the left of the spine, which is at the right of the picture.
        let (aorta, spine) = (across(85, 95, &red), across(85, 95, &bone));
        assert!(aorta.0 > spine.0 + w / 50, "{aorta:?} {spine:?}");
        // The shoulders are at the top.
        let shoulders = across(8, 16, &bone);
        assert!(shoulders.1 > 2 * spine.1, "{shoulders:?} {spine:?}");
    }
    let [a, b] = pictures.map(|p| p.rgba);
    let other = a
        .iter()
        .zip(&b)
        .filter(|(a, b)| a.abs_diff(**b) > 24)
        .count();
    assert!(other < a.len() / 100, "{other} of {}", a.len());
}

#[test]
fn work_ends_when_something_else_needs_the_computer() {
    let Some((device, queue, _guard)) = device() else {
        return;
    };
    let s = setup();
    let ctx = egui::Context::default();
    let mut heroes = Heroes::default();
    heroes.set_gpu(Some((device, queue)));
    let (study, series) = s.study(9000);
    settle(&mut heroes, &s, 9000, false);
    let turn = std::sync::Arc::clone(&heroes.turn);
    for wait in [0, 40, 200] {
        heroes.get(&ctx, &s.library, study, &series, true);
        assert!(heroes.is_busy());
        std::thread::sleep(Duration::from_millis(wait));
        let asked = Instant::now();
        heroes.rest();
        assert!(!heroes.is_busy());
        // The thread is over, and its memory is free.
        let free = crate::tasks::lock(&turn);
        assert!(asked.elapsed() < Duration::from_secs(5), "{wait}");
        drop(free);
    }
    assert_eq!(s.kept(), 0);
    // The image is still there, and the work begins again.
    let kinds = settle(&mut heroes, &s, 9000, true);
    assert_eq!(kinds, [Kind::Image(91, 180), Kind::Body]);
}

#[test]
fn other_studies_show_an_image_and_say_which() {
    let s = setup();
    let mut heroes = Heroes::default();
    // The MR, an X-ray, and a CT where there is no device for 3D.
    assert_eq!(settle(&mut heroes, &s, 9030, true), [Kind::Image(16, 30)]);
    assert_eq!(settle(&mut heroes, &s, 9003, true), [Kind::Image(1, 1)]);
    assert_eq!(settle(&mut heroes, &s, 9000, true), [Kind::Image(91, 180)]);

    // A key image goes first, as soon as it is marked.
    let (study, series) = s.study(9030);
    let frames = s.library.frame_entries(series[0].id).unwrap();
    s.library.set_key_image(frames[4].image, 0, true).unwrap();
    assert_eq!(settle(&mut heroes, &s, 9030, true), [Kind::KeyImage]);
    let series = s.library.series(study).unwrap();
    let ctx = egui::Context::default();
    let Seen::Picture(hero) = heroes.get(&ctx, &s.library, study, &series, true) else {
        panic!("a picture");
    };
    assert_eq!(hero.caption(), "Preview: key image");
    let sides = [&hero.sides.left, &hero.sides.right, &hero.sides.top];
    assert_eq!(sides, ["R", "L", "A"]);

    // Nothing with pixels.
    let ctx = egui::Context::default();
    let started = Instant::now();
    while !matches!(
        heroes.get(&ctx, &s.library, study, &[], true),
        Seen::Nothing
    ) {
        assert!(started.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn letters_belong_to_the_side_that_is_turned() {
    let sides = body::sides();
    assert!(sides.left.starts_with('R'), "{sides:?}");
    assert!(sides.right.starts_with('L'), "{sides:?}");
    assert!(sides.top.starts_with('H') && sides.bottom.starts_with('F'));
}
