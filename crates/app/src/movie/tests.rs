//! The tab with made-up series, and the files that come out of it.

use super::page::MoviePage;
use super::work::{Saved, Trouble};
use super::*;
use crate::app::App;
use crate::testing::make_test_data::dicom::{Dicom, ENDOSCOPY_CLASS, H264};
use crate::testing::make_test_data::print::make;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use viewer_dicom_core::DicomFile;
use viewer_engine::Command as Change;
use viewer_library::StudyQuery;
use viewer_video::encode::{can_encode, written};
use viewer_video::{Film as Video, Limits};

const BUTTON: &str = "Movie Export: this series as MP4 or PNG images";

fn page(app: &App) -> &MoviePage {
    app.features.movie.pages.values().last().expect("a tab")
}

fn change<R>(p: &mut Program, work: impl FnOnce(&mut MoviePage, &mut FeatureContext) -> R) -> R {
    let done = app(p).with_features(|f, cx| {
        let page = f.movie.pages.values_mut().last().expect("a tab");
        work(page, cx)
    });
    done.expect("the library is open")
}

fn settle(p: &mut Program) {
    p.run_steps(3);
    until(p, "the movie", |a| page(a).settled());
    p.run_steps(2);
}

/// The series with 24 numbered images, and the button of the viewer.
fn opened(folder: &Path) -> Program {
    let mut p = with_data(folder, 2, make);
    app(&mut p).report = None;
    app(&mut p).with_features(|f, _| {
        f.movie.dialog = |_, _, _, _, _| Err("no dialogs in tests".into());
    });
    open(&mut p, "EX-6000");
    tool(&mut p, BUTTON);
    settle(&mut p);
    p
}

fn save(p: &mut Program, format: Format, to: &Path) -> Result<Saved, Trouble> {
    change(p, |page, _| page.form.format = format);
    settle(p);
    change(p, |page, cx| page.save_to(to.to_owned(), cx));
    settle(p);
    let page = page(app(p));
    assert_eq!(page.wrong, None);
    page.report.clone().expect("a report")
}

/// The images of the cine are stored slice by slice, 12 phases of each.
#[test]
fn one_slice_in_all_phases_is_a_film() {
    use crate::testing::make_test_data::phases as data;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), data::STUDIES, data::make);
    app(&mut p).report = None;
    open(&mut p, "EX-3700");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 1);
    let mut wanted = Vec::new();
    for (name, joined) in [("Cine", true), ("Named phases", false)] {
        // Behind the tab with the movie nothing is loaded.
        let study = view(app(&mut p)).unwrap().study;
        app(&mut p).request(Request::OpenStudy(study, None));
        p.run_steps(2);
        let rows = view(app(&mut p)).unwrap().series_rows();
        let series = rows.iter().find(|r| r.description == name).unwrap().id;
        app(&mut p).with_view(id, |v, s| v.show_series(0, series, s));
        until(&mut p, "phases", |a| {
            let content = view(a).unwrap().active();
            view(a).unwrap().settled() && content.is_some_and(|c| c.phase().is_some())
        });
        app(&mut p).with_view(id, |v, _| v.apply(Change::GoTo(2)));
        p.run_steps(3);
        if joined {
            let content = view(app(&mut p)).unwrap().active().unwrap();
            wanted = content.key_images.entries();
            wanted.sort_by_key(|e| e.instance_number);
        }
        let command = app(&mut p).view_mut(id).unwrap().movie(10.0).unwrap();
        app(&mut p).request(Request::To(Kind::Movie, command));
        settle(&mut p);
        let text = format!("This slice in all phases ({})", data::PHASES);
        assert_eq!(p.query_by_label(&text).is_some(), joined);
        if joined {
            p.get_by_label(&text).click();
            settle(&mut p);
            let places = wanted[2 * data::PHASES as usize..].iter().take(12);
            let places: Vec<_> = places.map(|e| e.source.clone()).collect();
            assert_eq!(page(app(&mut p)).sources(), places);
            assert!(page(app(&mut p)).film().is_some());
        }
    }
}

fn png(path: &Path) -> (Vec<u8>, [u32; 2]) {
    let file = std::io::BufReader::new(fs::File::open(path).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgb).unwrap();
    (rgb, [info.width, info.height])
}

fn names(folder: &Path) -> Vec<String> {
    let all = fs::read_dir(folder).unwrap();
    let mut all: Vec<_> = all
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    all.sort();
    all
}

#[test]
fn it_offers_the_whole_series_without_naming_anybody() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    let page = page(app(&mut p));
    assert_eq!((page.images(), page.count()), (24, 24));
    assert!(!page.form.patient);
    assert_eq!(page.form.rate, 10.0);
    assert_eq!(page.about(), [""; 0]);
    let [width, height] = page.size().pixels;
    assert!(width % 2 == 0 && height % 2 == 0 && width >= 200, "{width}");
}

#[test]
fn a_part_of_the_series_and_other_sizes() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    change(&mut p, |page, _| {
        (page.form.first, page.form.last, page.form.every) = (5, 14, 3);
        page.form.height = Height::P720;
    });
    settle(&mut p);
    let to = folder.path().join("out");
    fs::create_dir(&to).unwrap();
    let saved = save(&mut p, Format::Png, &to).unwrap();
    assert_eq!((saved.pictures, saved.missing), (4, 0));
    assert_eq!(saved.path, to.join("Movie"));
    let files = ["0001.png", "0002.png", "0003.png", "0004.png"];
    assert_eq!(names(&saved.path), files);
    let pictures = files.map(|f| png(&saved.path.join(f)));
    assert_eq!(pictures[0].1[1], 720);
    for two in pictures.windows(2) {
        assert_ne!(two[0].0, two[1].0, "each has another number on it");
    }
    // Nothing is written over.
    let again = save(&mut p, Format::Png, &to).unwrap();
    assert_eq!(again.path, to.join("Movie 2"));
    assert_eq!(names(&to), ["Movie", "Movie 2"]);

    // The same images, one by one.
    change(&mut p, |page, _| {
        (page.form.first, page.form.last, page.form.every) = (8, 8, 1);
    });
    settle(&mut p);
    let one = save(&mut p, Format::Png, &to).unwrap();
    assert!(png(&one.path.join("0001.png")) == pictures[1]);
}

#[test]
fn it_looks_as_the_viewer_does_when_it_is_opened() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    let to = folder.path().join("out");
    fs::create_dir(&to).unwrap();
    let mean = |p: &mut Program| {
        change(p, |page, _| {
            (page.form.first, page.form.last, page.form.text) = (1, 1, false);
        });
        settle(p);
        let saved = save(p, Format::Png, &to).unwrap();
        let (rgb, [width, height]) = png(&saved.path.join("0001.png"));
        let row = (width * 3) as usize;
        // A place inside the square, away from the number and the letters.
        let at = (height as usize / 4) * row + row / 4 / 3 * 3;
        rgb[at]
    };
    let before = mean(&mut p);
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p)
        .view_mut(id)
        .unwrap()
        .apply(Change::ToggleInvert);
    // The film that is open stays as it is.
    assert_eq!(mean(&mut p), before);
    app(&mut p).request(Request::Show(FeatureTab(Kind::Movie, 1)));
    let command = app(&mut p).view_mut(id).unwrap().movie(10.0).unwrap();
    app(&mut p).request(Request::To(Kind::Movie, command));
    settle(&mut p);
    let after = mean(&mut p);
    assert!(after.abs_diff(255 - before) <= 2, "{before} and {after}");
}

#[test]
fn an_image_that_cannot_be_read_keeps_its_place() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make);
    app(&mut p).report = None;
    let library = app(&mut p).library().unwrap().clone();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    let study = rows.iter().find(|r| r.patient_id == "EX-6000").unwrap().id;
    let series = library.series(study).unwrap()[0].id;
    let entries = library.frame_entries(series).unwrap();
    fs::remove_file(&entries[6].source.path).unwrap();
    app(&mut p).request(ask(study, series));
    p.run_steps(3);
    settle(&mut p);
    assert_eq!(page(app(&mut p)).count(), 24);
    let about = page(app(&mut p)).about();
    assert!(
        about[0].starts_with("Images that cannot be read: 7."),
        "{about:?}"
    );
    let to = folder.path().join("out");
    fs::create_dir(&to).unwrap();
    let saved = save(&mut p, Format::Png, &to).unwrap();
    assert_eq!((saved.pictures, saved.missing), (24, 1));
}

#[test]
fn never_into_the_library_and_never_over_another_file_unasked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    let library = app(&mut p).library().unwrap().root().to_owned();
    let before = names(&library);
    let refused = save(&mut p, Format::Png, &library).unwrap_err();
    assert!(refused.to_string().contains("library"), "{refused}");
    assert_eq!(names(&library), before);

    // The system has asked about "Film", not about "Film.mp4".
    fs::write(folder.path().join("Film.mp4"), "something else").unwrap();
    change(&mut p, |page, cx| {
        page.form.format = Format::Mp4;
        page.save_to(folder.path().join("Film"), cx);
    });
    let wrong = page(app(&mut p)).wrong.clone().unwrap();
    assert!(wrong.contains("already"), "{wrong}");
    let left = fs::read_to_string(folder.path().join("Film.mp4")).unwrap();
    assert_eq!(left, "something else");
}

#[test]
fn a_stopped_movie_leaves_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    let to = folder.path().join("out");
    fs::create_dir(&to).unwrap();
    change(&mut p, |page, _| page.form.format = Format::Png);
    settle(&mut p);
    change(&mut p, |page, cx| {
        page.save_to(to.clone(), cx);
        page.cancel();
    });
    settle(&mut p);
    assert_eq!(page(app(&mut p)).report, Some(Err(Trouble::Stopped)));
    assert_eq!(names(&to), [""; 0]);
}

/// The film is read by the reader of this program and decoded by Windows, and compared with
/// the pictures that were wanted.
#[test]
fn an_mp4_has_the_right_images_in_order_and_time() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    change(&mut p, |page, _| page.form.rate = 12.5);
    let to = folder.path().join("Film.mp4");
    if let Err(e) = can_encode() {
        let _ = writeln!(std::io::stderr(), "WRITING MP4 NOT TESTED: {e}");
        assert_eq!(page(app(&mut p)).form.format, Format::Png, "the way out");
        change(&mut p, |page, _| page.form.format = Format::Mp4);
        settle(&mut p);
        change(&mut p, |page, cx| page.save_to(to.clone(), cx));
        settle(&mut p);
        let page = page(app(&mut p));
        let report = page.report.clone().unwrap().unwrap_err();
        assert!(report.to_string().contains("no H.264 encoder"), "{report}");
        assert_eq!(page.form.format, Format::Png);
        assert!(!names(folder.path()).iter().any(|n| n.contains("ilm")));
        return;
    }
    let pictures = save(&mut p, Format::Png, folder.path()).unwrap().path;
    let saved = save(&mut p, Format::Mp4, &to).unwrap();
    assert_eq!((saved.pictures, saved.missing), (24, 0));
    let tables = written(&to).unwrap();
    assert_eq!(tables.pictures, 24);
    assert!((tables.seconds - 24.0 / 12.5).abs() < 0.01, "{tables:?}");

    let size = [tables.width, tables.height].map(|n| n as u16);
    let stream = fs::read(&to).unwrap();
    let file = Dicom::new(1, 1, 1, ENDOSCOPY_CLASS, "ES", "Film").video(size, 24, 80, &stream);
    let path = folder.path().join("film.dcm");
    fs::write(&path, file.bytes(H264)).unwrap();
    let video = Video::open(&DicomFile::open(&path).unwrap(), Limits::default()).unwrap();
    let go_on = || false;
    assert_eq!(video.frame_count(&go_on), Ok(24));
    let rate = video.rate(&go_on).unwrap().unwrap();
    assert!((rate - 12.5).abs() < 0.01, "{rate}");
    let mut largest: f64 = 0.0;
    for i in 0..24 {
        let (wanted, _) = png(&pictures.join(format!("{:04}.png", i + 1)));
        let found = video.picture(i, &go_on).unwrap().to_rgba();
        let pairs = found
            .as_chunks::<4>()
            .0
            .iter()
            .zip(wanted.as_chunks::<3>().0);
        let off = pairs.map(|(a, b)| f64::from(a[1].abs_diff(b[1])));
        largest = largest.max(off.sum::<f64>() / f64::from(tables.width * tables.height));
    }
    let _ = writeln!(
        std::io::stderr(),
        "MP4: off by {largest:.2} of 255 on average"
    );
    assert!(largest < 3.0, "{largest}");
}

/// The tab for pictures, from the viewer.
fn images(folder: &Path, format: Format) -> Program {
    let mut p = with_data(folder, 2, make);
    app(&mut p).report = None;
    open(&mut p, "EX-6000");
    let id = view(app(&mut p)).unwrap().id;
    let command = app(&mut p).view_mut(id).unwrap().images(format).unwrap();
    app(&mut p).request(Request::To(Kind::Movie, command));
    p.run_steps(3);
    settle(&mut p);
    p
}

#[test]
fn one_image_becomes_one_file_and_replaces_none_unasked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = images(folder.path(), Format::Jpeg);
    p.get_by_label_contains("JPEG loses quality");
    let now = page(app(&mut p));
    assert_eq!((now.count(), now.names()), (1, Names::One));
    assert_eq!(now.file_name().as_deref(), Some("Image 0001.jpg"));
    assert!(!now.form.patient && !now.form.named_files);

    let to = folder.path().join("out");
    fs::create_dir(&to).unwrap();
    let mut before = None;
    for format in [Format::Jpeg, Format::Png, Format::Tiff] {
        let file = to.join(format!("one.{}", format.extension()));
        let saved = save(&mut p, format, &file).unwrap();
        assert_eq!((saved.pictures, &saved.path), (1, &file));
        let read = image::open(&file).unwrap().to_rgb8();
        let size = page(app(&mut p)).size().pixels;
        assert_eq!(<[u32; 2]>::from(read.dimensions()), size);
        let old = before.replace(read.clone());
        if let Some(old) = old {
            let off = old.iter().zip(read.iter());
            let off: u64 = off.map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
            assert!(off / (read.len() as u64) < 3);
        }
    }
    assert_eq!(names(&to), ["one.jpg", "one.png", "one.tif"]);

    // The system has asked about "two", not about "two.tif".
    fs::write(to.join("two.tif"), "something else").unwrap();
    change(&mut p, |page, cx| page.save_to(to.join("two"), cx));
    let wrong = page(app(&mut p)).wrong.clone().unwrap();
    assert!(wrong.contains("already"), "{wrong}");
    let left = fs::read_to_string(to.join("two.tif")).unwrap();
    assert_eq!(left, "something else");
}

#[test]
fn a_study_gets_folders_and_nobody_is_named_unasked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = images(folder.path(), Format::Png);
    let row = {
        let of = view(app(&mut p)).unwrap().study;
        app(&mut p).library().unwrap().study(of).unwrap().unwrap()
    };
    let to = folder.path().join("out");
    fs::create_dir(&to).unwrap();
    change(&mut p, |page, _| {
        page.form.extent = page::Extent::Study;
        page.form.height = Height::File;
    });
    settle(&mut p);
    let count = page(app(&mut p)).count();
    assert!(count >= 24);
    let saved = save(&mut p, Format::Png, &to).unwrap();
    assert_eq!((saved.pictures, saved.missing), (count, 0));
    assert_eq!(saved.path, to.join("Images"));
    let name = viewer_library::display_name(&row.patient_name);
    assert!(!name.is_empty());
    let all = |folder: &Path| {
        let mut out = Vec::new();
        let mut rest = vec![folder.to_owned()];
        while let Some(next) = rest.pop() {
            for file in fs::read_dir(next).unwrap() {
                let path = file.unwrap().path();
                if path.is_dir() {
                    rest.push(path.clone());
                } else {
                    out.push(path);
                }
            }
        }
        out.sort();
        out
    };
    let files = all(&saved.path);
    assert_eq!(files.len(), count);
    let within = |f: &PathBuf| f.strip_prefix(&to).unwrap().to_string_lossy().into_owned();
    for file in files.iter().map(within) {
        assert!(
            !file.contains(&name) && !file.contains(&row.patient_id),
            "{file}"
        );
        assert!(file.contains("Image 0"), "{file}");
    }

    // Not the names on the pictures, and not those of the files: each is a choice of its own.
    let before = png(&files[0]);
    change(&mut p, |page, _| page.form.named_files = true);
    settle(&mut p);
    let saved = save(&mut p, Format::Png, &to).unwrap();
    let named = saved
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(named.starts_with(&format!("Images {name}")), "{named}");
    assert!(png(&all(&saved.path)[0]) == before);
}

#[test]
fn files_of_a_merged_study_are_named_after_their_own_patient() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, make);
    app(&mut p).report = None;
    let library = app(&mut p).library().unwrap().clone();
    let rows = [0, 1].map(|i| app(&mut p).browser.row(i).unwrap().clone());
    let at = rows.iter().position(|r| r.patient_id == "EX-6000").unwrap();
    let (own, other) = (&rows[at], &rows[1 - at]);
    let name = |r: &viewer_library::StudyRow| viewer_library::display_name(&r.patient_name);
    assert_ne!(name(own), name(other));
    let theirs = library.series(own.id).unwrap();
    let theirs = theirs.iter().find(|s| s.frame_count > 1).unwrap().id;
    // The series of the one is shown in the study of the other.
    library.merge_studies(other.id, &[own.id]).unwrap();
    let mut folder_of = |series| {
        app(&mut p).request(ask_images(other.id, series, Format::Png));
        p.run_steps(3);
        settle(&mut p);
        change(&mut p, |page, _| page.form.named_files = true);
        settle(&mut p);
        let page = page(app(&mut p));
        match page.names() {
            Names::Images(folder, _) => folder,
            // The study of the other has only one image.
            Names::One => page.file_name().unwrap(),
            names => panic!("{names:?} of {series:?}"),
        }
    };
    let named = folder_of(Some(theirs));
    assert!(named.contains(&name(own)), "{named}");
    assert!(!named.contains(&name(other)), "{named}");
    // Of both: nobody.
    assert_eq!(folder_of(None), "Images");
    library.unmerge(&[own.id]).unwrap();
    assert!(folder_of(None).contains(&name(other)));
}

/// A file without a window begins with one that is made of its values, in both.
#[test]
fn a_series_without_a_window_looks_as_in_the_viewer() {
    use crate::testing::make_test_data::mpr;
    use viewer_types::{Pixels, VoiFunction};
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), mpr::STUDIES, mpr::make);
    app(&mut p).report = None;
    open(&mut p, "EX-3001");
    let id = view(app(&mut p)).unwrap().id;
    let a = app(&mut p);
    let pet = a.view_mut(id).unwrap().series_named("PET").unwrap();
    a.set_layout(id, 1, 1);
    a.with_view(id, |v, s| v.show_series(0, pet, s));
    until(&mut p, "view", |a| view(a).unwrap().settled());
    let view_now = app(&mut p).view_mut(id).unwrap();
    let middle = view_now.active().unwrap().viewport.frame_count() / 2;
    view_now.apply(Change::GoTo(middle));
    until(&mut p, "view", |a| view(a).unwrap().settled());
    let content = view(app(&mut p)).unwrap().active().unwrap();
    let now = content.viewport.windowing().unwrap();
    let inverted = content.viewport.state().invert;
    for movie in [false, true] {
        let view = app(&mut p).view_mut(id).unwrap();
        let command = if movie {
            view.movie(10.0)
        } else {
            view.images(Format::Png)
        };
        app(&mut p).request(Request::To(Kind::Movie, command.unwrap()));
        p.run_steps(3);
        settle(&mut p);
        change(&mut p, |page, _| {
            page.form.height = Height::File;
            (page.form.text, page.form.rois) = (false, false);
            if movie {
                (page.form.first, page.form.last) = (middle + 1, middle + 1);
            }
        });
        settle(&mut p);
        let film = page(app(&mut p)).film().unwrap().clone();
        let picture = film.on_page(0).next().unwrap().0.clone();
        let to = folder.path().join(format!("out-{movie}"));
        fs::create_dir(&to).unwrap();
        let to = if movie { to } else { to.join("0001.png") };
        let saved = save(&mut p, Format::Png, &to).unwrap();
        let file = if movie {
            saved.path.join("0001.png")
        } else {
            to
        };
        let (rgb, [width, _]) = png(&file);
        let columns = picture.header.width;
        let more = width / columns;
        let source = crate::films::source();
        let frame =
            viewer_engine::FrameSource::decode(&source, &picture.source, &Default::default());
        let frame = frame.unwrap();
        let Pixels::Gray(values) = &frame.frame.pixels else {
            panic!("not grey");
        };
        assert_ne!(now.function, VoiFunction::Lut);
        let mut seen = std::collections::BTreeSet::new();
        for y in picture.header.height / 4..picture.header.height * 3 / 4 {
            for x in columns / 4..columns * 3 / 4 {
                let value = f64::from(values[(y * columns + x) as usize]);
                let from = now.window.center - now.window.width / 2.0;
                let grey = ((value - from) / now.window.width).clamp(0.0, 1.0) * 255.0;
                let wanted = if inverted { 255.0 - grey } else { grey };
                let place = (y * more + more / 2) * width + x * more + more / 2;
                let is = rgb[(place * 3) as usize];
                assert!(
                    (f64::from(is) - wanted).abs() < 2.0,
                    "{value}: {is}, {wanted}"
                );
                seen.insert(is);
            }
        }
        // Also between black and white, where the window counts.
        let grey = seen.iter().any(|g| (1..255).contains(g));
        assert!(grey, "{seen:?}");
    }
}

#[test]
fn an_image_with_the_pixels_of_its_file_keeps_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = images(folder.path(), Format::Png);
    let id = view(app(&mut p)).unwrap().id;
    let nearest = Change::SetInterpolation(viewer_engine::Interpolation::Nearest);
    app(&mut p).view_mut(id).unwrap().apply(nearest);
    let command = app(&mut p)
        .view_mut(id)
        .unwrap()
        .images(Format::Png)
        .unwrap();
    app(&mut p).request(Request::To(Kind::Movie, command));
    p.run_steps(3);
    settle(&mut p);
    change(&mut p, |page, _| {
        page.form.height = Height::File;
        (page.form.text, page.form.rois) = (false, false);
    });
    settle(&mut p);
    let film = page(app(&mut p)).film().unwrap().clone();
    let picture = film.on_page(0).next().unwrap().0.clone();
    let [columns, rows] = [picture.header.width, picture.header.height];
    let file = folder.path().join("one.png");
    save(&mut p, Format::Png, &file).unwrap();
    let (rgb, [width, height]) = png(&file);
    let more = width / columns;
    assert_eq!((more * columns, more >= 1), (width, true));
    // The line below says what every picture says.
    assert!(height > more * rows);
    let source = crate::films::source();
    let frame = viewer_engine::FrameSource::decode(&source, &picture.source, &Default::default());
    let viewer_types::Pixels::Gray(values) = &frame.unwrap().frame.pixels else {
        panic!("not grey");
    };
    // The middles of the pixels are as in the file, in the same order from dark to bright.
    let at = |x: u32, y: u32| {
        let (x, y) = (x * more + more / 2, y * more + more / 2);
        rgb[((y * width + x) * 3) as usize]
    };
    let value = |x: u32, y: u32| values[(y * columns + x) as usize];
    let mut pairs = Vec::new();
    // Away from the letters of the sides and the line below.
    for y in rows / 4..rows * 3 / 4 {
        for x in columns / 4..columns * 3 / 4 {
            pairs.push((value(x, y), at(x, y)));
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let same = |w: &[(f32, u8)]| (w[0].0 == w[1].0) == (w[0].1 == w[1].1) && w[0].1 <= w[1].1;
    assert!(pairs.windows(2).all(same), "{pairs:?}");
    assert_ne!(pairs[0].1, pairs[pairs.len() - 1].1);
}
