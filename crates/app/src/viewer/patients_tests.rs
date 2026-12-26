//! Images of two patients in one study, and what new files say about the side of the body and
//! names in the pixels.

use super::less::How;
use super::marked::Marked;
use super::tools_tests::{active, go, saved, settle, study, text};
use crate::app::App;
use crate::feature::{Command as Do, Feature, Kind, Request};
use crate::mpr::Adding;
use crate::testing::make_test_data::dicom::{
    CT_CLASS, Canvas, DX_CLASS, Dicom, EXPLICIT, Files, US_CLASS,
};
use crate::testing::make_test_data::tools as data;
use crate::testing::*;
use crate::volume3d::Adding as On3d;
use dicom_dictionary_std::tags;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use viewer_engine::{Channel, Kernel};
use viewer_library::{Library, Recoder, SeriesId, StudyFilter, StudyId, StudyQuery};
use viewer_media::{Recode, Unsuitable};

const VESSELS: [&str; 2] = ["Example^Vessels", "EX-4002"];
const FRAME: &str = "2.25.301794261948172.4002.1";

/// Legs as in the study that they are laid over. Study 4002 has the same UID, whoever it is of.
fn legs(
    files: &mut Files,
    [study, series]: [u32; 2],
    name: &str,
    [patient, id]: [&str; 2],
) -> io::Result<()> {
    let [wide, high] = data::LEGS;
    let corner = data::LEGS.map(|n| -(n as f64) / 2.0);
    for i in 1..=data::LEG_SLICES[0] {
        let z = f64::from(i - 1) * 2.0;
        let mut c = Canvas::new(wide, high, 0.0);
        c.paint(|x, y| Some(data::leg(corner[0] + x, corner[1] + y, z) as f32));
        let file = Dicom::new(study, series, i, CT_CLASS, "CT", name)
            .patient(patient, id, "19550303", "O")
            .study("20260803", "Legs")
            .plane([corner[0], corner[1], z], "1\\0\\0\\0\\1\\0", [1.0; 2], 2.0)
            .set(0x0020, 0x0052, "UI", FRAME)
            .signed(&c, 0.0, 1.0);
        files.write(&format!("{study}-{series}/{i}.dcm"), file.bytes(EXPLICIT))?;
    }
    Ok(())
}

fn of_patient(library: &Library, id: &str) -> Vec<StudyId> {
    let query = StudyQuery {
        filter: StudyFilter {
            patient_id: id.into(),
            ..StudyFilter::default()
        },
        ..StudyQuery::default()
    };
    let rows = library.studies(&query).unwrap().rows;
    rows.iter().map(|r| r.id).collect()
}

fn library(p: &mut Program) -> Library {
    app(p).library().unwrap().clone()
}

/// The legs with another study of the patient, and with one of another patient that has the
/// same UIDs. The numbers begin with the study of the legs.
fn imported(folder: &Path) -> (Program, Vec<StudyId>) {
    let make = |to: &Path| {
        let first = data::make(to)?;
        let mut files = Files::new(to);
        legs(&mut files, [4012, 1], "Later", VESSELS)?;
        let other = ["Second^Person", "EX-4102"];
        legs(&mut files, [4002, 7], "Of another", other)?;
        legs(&mut files, [4002, 8], "Of another too", other)?;
        legs(
            &mut files,
            [4022, 1],
            "Of a third",
            ["Third^Person", "EX-4103"],
        )?;
        Ok(first + files.count)
    };
    let mut p = with_data(folder, data::STUDIES + 3, make);
    app(&mut p).report = None;
    let library = library(&mut p);
    let mut all = of_patient(&library, "EX-4002");
    let has = |s: &StudyId| {
        let all = library.series(*s).unwrap();
        all.iter().any(|r| r.description == "With contrast")
    };
    all.sort_by_key(|s| !has(s));
    all.extend(of_patient(&library, "EX-4102"));
    all.extend(of_patient(&library, "EX-4103"));
    assert_eq!(all.len(), 4);
    (p, all)
}

/// The first three as one study.
fn merged(folder: &Path) -> Program {
    let (mut p, all) = imported(folder);
    library(&mut p).merge_studies(all[0], &all[1..3]).unwrap();
    app(&mut p).request(Request::LibraryChanged);
    until(&mut p, "one study", |a| {
        a.browser.total() == Some(data::STUDIES + 1)
    });
    p
}

fn join(p: &mut Program, studies: &[StudyId]) {
    let library = library(p);
    let patient = |s: &StudyId| library.spellings(*s).unwrap()[0].patient;
    let patients: Vec<_> = studies.iter().map(patient).collect();
    library.join_patients(&patients).unwrap();
    app(p).request(Request::LibraryChanged);
}

/// As [`merged`], and the user has said that both are one patient. The files name two.
fn joined(folder: &Path) -> Program {
    let (mut p, all) = imported(folder);
    join(&mut p, &[all[0], all[2]]);
    library(&mut p).merge_studies(all[0], &all[1..3]).unwrap();
    app(&mut p).request(Request::LibraryChanged);
    until(&mut p, "one study", |a| {
        a.browser.total() == Some(data::STUDIES + 1)
    });
    p
}

const BOTH: [fn(&Path) -> Program; 2] = [merged, joined];

fn show(p: &mut Program, series: SeriesId) {
    let id = study(p).id;
    app(p).with_view(id, |v, s| v.show_series(0, series, s));
    settle(p);
}

fn named(p: &mut Program, name: &str) -> SeriesId {
    study(p).series_named(name).unwrap()
}

fn offered(p: &mut Program) -> Vec<String> {
    let all = study(p).fusable(0).into_iter();
    all.map(|r| r.description.clone()).collect()
}

fn refused(p: &mut Program) -> String {
    let id = study(p).id;
    let library = library(p);
    let of = study(p).study;
    let before = library.series(of).unwrap().len();
    app(p).with_view(id, |v, s| v.save_changed(false, s));
    until(p, "an answer", |a| view(a).unwrap().saving().said.is_some());
    assert_eq!(library.series(of).unwrap().len(), before);
    let said = study(p).saving().said.clone().unwrap();
    said.expect_err("it was saved")
}

#[test]
fn series_of_another_patient_are_not_offered() {
    BOTH.into_iter().for_each(offers_no_other);
}

fn offers_no_other(merged: fn(&Path) -> Program) {
    let folder = tempfile::tempdir().unwrap();
    let mut p = merged(folder.path());
    open(&mut p, "EX-4002");
    let own = named(&mut p, "With contrast");
    show(&mut p, own);
    let names = offered(&mut p);
    assert!(names.iter().any(|n| n == "Later"), "{names:?}");
    assert!(
        !names.iter().any(|n| n.starts_with("Of another")),
        "{names:?}"
    );
    // Also not when somebody asks for it by its number, as a view that was saved does.
    let theirs = named(&mut p, "Of another");
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.subtract_series(theirs, s));
    settle(&mut p);
    assert!(active(&mut p).over().is_none() && active(&mut p).less().is_none());
    // Between those of the other patient it is as always.
    show(&mut p, theirs);
    assert_eq!(offered(&mut p), ["Of another too"]);
}

#[test]
fn mpr_fuses_no_series_of_another_patient() {
    BOTH.into_iter().for_each(mpr_fuses_no_other);
}

fn mpr_fuses_no_other(merged: fn(&Path) -> Program) {
    let folder = tempfile::tempdir().unwrap();
    let mut p = merged(folder.path());
    open(&mut p, "EX-4002");
    let [own, theirs] = ["With contrast", "Of another"].map(|n| named(&mut p, n));
    let ask = Request::To(Kind::Mpr, Do::Fuse(own, theirs));
    app(&mut p).request(ask);
    p.step();
    until(&mut p, "the MPR window", |a| a.features.mpr.settled());
    let mpr = &mut app(&mut p).features.mpr;
    let tab = (0..50).find(|t| mpr.window_mut(*t).is_some()).unwrap();
    let window = mpr.window_mut(tab).unwrap();
    let names: Vec<_> = window.candidates().into_iter().map(|c| c.1).collect();
    assert!(names.iter().any(|n| n.contains("Later")), "{names:?}");
    assert!(!names.iter().any(|n| n.contains("Of another")), "{names:?}");
    assert!(window.scene().is_none_or(|s| s.over.is_none()));
}

/// No more than MPR. So no picture of the window can be made of both, on paper or elsewhere.
#[test]
fn a_volume_gets_no_series_of_another_patient() {
    for merged in BOTH {
        let folder = tempfile::tempdir().unwrap();
        let mut p = merged(folder.path());
        open(&mut p, "EX-4002");
        let [own, theirs] = ["With contrast", "Of another"].map(|n| named(&mut p, n));
        app(&mut p).request(Request::To(Kind::Volume3d, Do::OpenSeries(own)));
        p.step();
        let volumes = &app(&mut p).features.volume3d;
        let tab = (0..50).rev().find(|t| volumes.window(*t).is_some());
        let tab = tab.unwrap();
        until(&mut p, "the volume", |a| {
            let window = a.features.volume3d.window(tab);
            window.is_some_and(|w| w.scene().is_some())
        });
        app(&mut p).with_features(|f, cx| f.volume3d.fuse(tab, theirs, cx));
        until(&mut p, "an answer", |a| {
            let window = a.features.volume3d.window(tab).unwrap();
            matches!(window.adding, On3d::Failed(..))
        });
        let window = app(&mut p).features.volume3d.window(tab).unwrap();
        assert!(matches!(&window.adding, On3d::Failed(why, _) if why.contains("another patient")));
        assert!(window.scene().unwrap().over.is_none());
    }
}

#[test]
fn the_wheel_does_not_go_on_to_another_patient() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = merged(folder.path());
    open(&mut p, "EX-4002");
    let rows = study(&mut p).series_rows().to_vec();
    let other = |r: &viewer_library::SeriesRow| {
        let from = r.merged_from.as_ref();
        from.is_some_and(|m| m.other_patient)
    };
    // The last one before those of the other patient.
    let at = rows.iter().position(other).unwrap();
    show(&mut p, rows[at - 1].id);
    let v = study(&mut p);
    assert_eq!(v.series_after(0, true, false), Some(rows[at].id));
    assert_eq!(v.series_after(0, true, true), None);
}

#[test]
fn series_of_two_patients_are_never_shown_as_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = merged(folder.path());
    open(&mut p, "EX-4002");
    let [own, later] = ["With contrast", "Later"].map(|n| named(&mut p, n));
    let [theirs, too] = ["Of another", "Of another too"].map(|n| named(&mut p, n));
    show(&mut p, own);
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.show_as_one(&[own, theirs], s));
    p.run_steps(3);
    let said = "Images of two patients are never shown as one series";
    let written = texts(&p, p.ctx.content_rect()).join("\n");
    assert!(written.contains(said), "{written}");
    assert_eq!(study(&mut p).front().unwrap().0, own);
    for one in [[own, later], [theirs, too]] {
        app(&mut p).with_view(id, |v, s| v.show_as_one(&one, s));
        settle(&mut p);
        assert!(super::arranged::is_mixed(study(&mut p).front().unwrap().0));
    }
    // Also when the view does not know better, the library is asked.
    for row in &mut study(&mut p).series {
        row.merged_from = None;
    }
    app(&mut p).with_view(id, |v, s| v.show_as_one(&[own, theirs], s));
    until(&mut p, "an answer", |a| {
        matches!(view(a).unwrap().tiles()[0], super::Tile::Failed(..))
    });
}

/// The arrangement keeps its number, and says and allows what the library knows now.
#[test]
fn an_arrangement_follows_studies_that_are_merged_and_parted() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = merged(folder.path());
    let library = library(&mut p);
    let first = of_patient(&library, "EX-4002")[0];
    let study_of = |name: &str| {
        let rows = library.series(first).unwrap();
        let row = rows.iter().find(|r| r.description == name).unwrap();
        row.merged_from.as_ref().unwrap().study.id
    };
    let [theirs, later] = ["Of another", "Later"].map(study_of);
    let marked = |p: &mut Program| {
        let from = active(p).row.merged_from.clone();
        from.map(|m| m.other_patient)
    };
    let join = |p: &mut Program, names: [&str; 2]| {
        let both = names.map(|n| named(p, n));
        let id = study(p).id;
        app(p).with_view(id, |v, s| v.show_as_one(&both, s));
        settle(p);
        study(p).front().unwrap().0
    };
    let alike = ["Of another", "Of another too"];

    // Made in the study of the other patient, while it was alone.
    library.unmerge(&[theirs]).unwrap();
    let id = app(&mut p).open(theirs, None).unwrap();
    settle(&mut p);
    let before = join(&mut p, alike);
    assert_eq!(marked(&mut p), None);
    app(&mut p).close_view(id);
    library.merge_studies(first, &[theirs]).unwrap();
    app(&mut p).open(first, None).unwrap();
    settle(&mut p);
    assert_eq!(join(&mut p, alike), before);
    assert_eq!(marked(&mut p), Some(true));
    assert_eq!(study(&mut p).study, first);

    let changed = |p: &mut Program| {
        app(p).browser_request(crate::browser::Request::StudyChanged(first));
        until(p, "read again", |a| view(a).unwrap().settled());
        p.run_steps(3);
        match &study(p).tiles()[0] {
            super::Tile::Failed(row, why) => (row.id, why.clone()),
            tile => (tile.series().unwrap(), String::new()),
        }
    };
    // Parted and merged again while it is on the screen.
    library.unmerge(&[theirs]).unwrap();
    let (id, why) = changed(&mut p);
    assert_eq!(id, before);
    assert!(why.contains("not in the study any more"), "{why}");
    let written = texts(&p, p.ctx.content_rect()).join("\n");
    assert!(written.contains("not in the study any more"), "{written}");
    library.merge_studies(first, &[theirs]).unwrap();
    assert_eq!(changed(&mut p), (before, String::new()));
    settle(&mut p);
    assert_eq!(marked(&mut p), Some(true));

    // One of two studies that were of one patient turns out to be of another one.
    let both = join(&mut p, ["With contrast", "Later"]);
    let db = rusqlite::Connection::open(library.root().join("library.sqlite")).unwrap();
    let what = "UPDATE study SET patient = (SELECT patient FROM study WHERE id = ?1) WHERE id = ?2";
    assert_eq!(db.execute(what, [theirs.0, later.0]).unwrap(), 1);
    let (id, why) = changed(&mut p);
    assert_eq!(id, both);
    assert!(why.contains("Images of two patients"), "{why}");
}

/// Whatever the view has let through.
#[test]
fn a_new_file_is_never_made_of_two_patients() {
    BOTH.into_iter().for_each(makes_no_file_of_two);
}

fn makes_no_file_of_two(merged: fn(&Path) -> Program) {
    let folder = tempfile::tempdir().unwrap();
    let mut p = merged(folder.path());
    open(&mut p, "EX-4002");
    let own = named(&mut p, "With contrast");
    show(&mut p, own);
    go(&mut p, 10);
    let theirs = named(&mut p, "Of another");
    for row in &mut study(&mut p).series {
        row.merged_from = None;
    }
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.subtract_series(theirs, s));
    settle(&mut p);
    study(&mut p).accept_fusion(0);
    settle(&mut p);
    assert!(active(&mut p).shown().unwrap().1.header.joined.is_some());
    let why = refused(&mut p);
    assert!(why.contains("two patients"), "{why}");
    // It is true for patients that were joined, too.
    assert!(why.contains("or one with different names, IDs"), "{why}");
    assert!(!why.contains("Person") && !why.contains("Vessels"), "{why}");
}

/// Two studies whose files have the same name and ID make one series, as before.
#[test]
fn a_new_file_is_made_of_two_studies_of_one_patient() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = joined(folder.path());
    open(&mut p, "EX-4002");
    let own = named(&mut p, "With contrast");
    show(&mut p, own);
    go(&mut p, 10);
    let later = named(&mut p, "Later");
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.subtract_series(later, s));
    settle(&mut p);
    study(&mut p).accept_fusion(0);
    settle(&mut p);
    assert!(active(&mut p).shown().unwrap().1.header.joined.is_some());
    assert_eq!(saved(&mut p, false).1.len(), 1);
}

/// Two others that were joined: between their series it is as with any two patients.
#[test]
fn others_that_were_joined_are_not_mixed_either() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, all) = imported(folder.path());
    join(&mut p, &all[2..]);
    library(&mut p).merge_studies(all[0], &all[1..]).unwrap();
    app(&mut p).request(Request::LibraryChanged);
    until(&mut p, "one study", |a| {
        a.browser.total() == Some(data::STUDIES)
    });
    open(&mut p, "EX-4002");
    let theirs = named(&mut p, "Of another");
    show(&mut p, theirs);
    assert_eq!(offered(&mut p), ["Of another too"]);
}

/// Series of two studies that are not merged reach MPR from the list. One of the same patient
/// is laid over the other, and one of a patient that was joined is not.
#[test]
fn mpr_fuses_no_studies_that_name_two_patients() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, all) = imported(folder.path());
    join(&mut p, &[all[0], all[3]]);
    let library = library(&mut p);
    let series = |study: StudyId, name: &str| {
        let all = library.series(study).unwrap();
        all.iter().find(|r| r.description == name).unwrap().id
    };
    let own = series(all[0], "With contrast");
    for (over, fits) in [
        (series(all[1], "Later"), true),
        (series(all[3], "Of a third"), false),
    ] {
        let ask = Request::To(Kind::Mpr, Do::Fuse(own, over));
        app(&mut p).request(ask);
        p.step();
        let mpr = |a: &App| {
            let window = (0..50).rev().find_map(|t| a.features.mpr.window(t));
            window.map(|w| match &w.adding {
                Adding::Failed(why) => Some(Err(why.clone())),
                Adding::Refused(..) => Some(Ok(())),
                _ => w.scene().and_then(|s| s.over.as_ref()).map(|_| Ok(())),
            })
        };
        until(&mut p, "an answer", |a| mpr(a).flatten().is_some());
        let said = mpr(app(&mut p)).flatten().unwrap();
        assert_eq!(said.is_ok(), fits, "{said:?}");
        if let Err(why) = said {
            assert!(why.contains("name different patients"), "{why}");
        }
        let mpr = &mut app(&mut p).features.mpr;
        let tab = (0..50).rev().find(|t| mpr.window(*t).is_some()).unwrap();
        mpr.window_mut(tab).unwrap().adding = Adding::Nothing;
    }
}

fn mark(library: &Library, series: SeriesId, image: usize) {
    let entry = library.frame_entries(series).unwrap()[image].clone();
    library
        .set_key_image(entry.image, entry.source.frame, true)
        .unwrap();
}

#[test]
fn collected_images_take_nothing_off_each_other() {
    BOTH.into_iter().for_each(collects_without_mixing);
}

fn collects_without_mixing(merged: fn(&Path) -> Program) {
    let folder = tempfile::tempdir().unwrap();
    let mut p = merged(folder.path());
    let library = library(&mut p);
    open(&mut p, "EX-4002");
    let [own, theirs] = ["With contrast", "Of another"].map(|n| named(&mut p, n));
    mark(&library, own, 4);
    mark(&library, theirs, 4);
    show(&mut p, Marked::Keys.id(None));
    assert_eq!(active(&mut p).viewport.frame_count(), 2);
    assert_eq!(offered(&mut p), Vec::<String>::new());
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.subtract_with(Some(1), s.loader));
    settle(&mut p);
    assert!(active(&mut p).subtraction().is_none());
    // Each alone, but not both in one series.
    active(&mut p).set_filter(Some(Kernel::sharpen()), false);
    settle(&mut p);
    assert_eq!(saved(&mut p, false).1.len(), 1);
    app(&mut p).with_view(id, |v, s| v.save_changed(true, s));
    until(&mut p, "an answer", |a| {
        view(a).unwrap().saving().said.is_some()
    });
    let said = study(&mut p).saving().said.clone().unwrap();
    assert!(said.unwrap_err().contains("two patients"));
}

/// An image that is left out does not change which study the others go to.
#[test]
fn each_file_goes_to_the_study_of_its_image() {
    let folder = tempfile::tempdir().unwrap();
    let make = |to: &Path| {
        let first = data::make(to)?;
        let mut files = Files::new(to);
        legs(&mut files, [4012, 1], "Later", VESSELS)?;
        Ok(first + files.count)
    };
    let mut p = with_data(folder.path(), data::STUDIES + 1, make);
    app(&mut p).report = None;
    let library = library(&mut p);
    let all = of_patient(&library, "EX-4002");
    let with = |name: &str| {
        let has = |s: &&StudyId| {
            let rows = library.series(**s).unwrap();
            rows.iter().any(|r| r.description == name)
        };
        *all.iter().find(has).unwrap()
    };
    let (first, second) = (with("With contrast"), with("Later"));
    library.merge_studies(first, &[second]).unwrap();
    app(&mut p).request(Request::LibraryChanged);
    until(&mut p, "one study", |a| {
        a.browser.total() == Some(data::STUDIES)
    });
    open(&mut p, "EX-4002");
    let [own, later] = ["With contrast", "Later"].map(|n| named(&mut p, n));
    // As far from each other as the slices of the other series are.
    mark(&library, own, 1);
    mark(&library, later, 2);
    show(&mut p, Marked::Keys.id(None));
    let less = named(&mut p, "Without contrast");
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.fuse(0, less, s));
    settle(&mut p);
    // The first image lies before the other series then.
    study(&mut p)
        .over_in(0, |over| over.moved = data::STEPPED)
        .unwrap();
    study(&mut p).accept_fusion(0);
    active(&mut p).set_less(Some(How::default()));
    settle(&mut p);
    let before = library.series(second).unwrap().len() + 1;
    let (_, images) = saved(&mut p, true);
    let said = study(&mut p).saving().said.clone().unwrap().unwrap();
    assert!(said.contains("1 image is left out"), "{said}");
    assert_eq!(images.len(), 1);
    let uid = library.separate_study(second).unwrap().unwrap();
    let uid = uid.study_instance_uid.unwrap();
    assert_eq!(text(&images[0].1, tags::STUDY_INSTANCE_UID), uid);
    library.unmerge(&[second]).unwrap();
    assert_eq!(library.series(second).unwrap().len(), before);
}

/// X-rays and ultrasound: the class, and what is in the header beside the pixels.
fn sided(files: &mut Files, series: u32, class: &str, name: &str, more: &[(u16, u16, &str)]) {
    for i in 1..=2 {
        let mut c = Canvas::new(64, 48, 100.0);
        c.square(4, 4, 10, 100.0 * i as f32 + 300.0);
        let mut file = Dicom::new(4300, series, i, class, "OT", name)
            .patient("Example^Sides", "EX-4300", "19600101", "F")
            .study("20261201", "Sides")
            .pixels(64, 48, 1, "MONOCHROME2", 16, c.stored(0.0, 1.0));
        for (group, element, value) in more {
            file = file.set(*group, *element, "CS", value);
        }
        let path = format!("sides/{series}-{i}.dcm");
        files.write(&path, file.bytes(EXPLICIT)).unwrap();
    }
}

/// Group, element and value.
type More = &'static [(u16, u16, &'static str)];

const SERIES: [(&str, &str, More); 5] = [
    (
        "Mammogram R",
        DX_CLASS,
        &[
            (0x0020, 0x0062, "R"),
            (0x0020, 0x0020, "P\\FR"),
            (0x0028, 0x0301, "NO"),
        ],
    ),
    (
        "Mammogram L",
        DX_CLASS,
        &[(0x0020, 0x0062, "L"), (0x0020, 0x0020, "A\\FL")],
    ),
    (
        "Hand L",
        DX_CLASS,
        &[(0x0020, 0x0060, "L"), (0x0020, 0x0020, "R\\F")],
    ),
    ("Ultrasound", US_CLASS, &[(0x0028, 0x0301, "YES")]),
    ("Nothing said", US_CLASS, &[]),
];

fn sides(folder: &Path) -> Program {
    let make = |to: &Path| {
        let mut files = Files::new(to);
        for (n, (name, class, more)) in SERIES.iter().enumerate() {
            sided(&mut files, n as u32 + 1, class, name, more);
        }
        Ok(files.count)
    };
    let mut p = with_data(folder, 1, make);
    app(&mut p).report = None;
    open(&mut p, "EX-4300");
    p
}

#[test]
fn the_side_of_the_body_and_names_in_the_pixels_are_kept() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = sides(folder.path());
    for (name, _, more) in SERIES {
        let series = named(&mut p, name);
        show(&mut p, series);
        active(&mut p).set_filter(Some(Kernel::sharpen()), false);
        // A view that is turned does not turn the pixels of the file, nor its sides.
        study(&mut p).apply(viewer_engine::Command::FlipHorizontal);
        settle(&mut p);
        for colour in [None, Some(Channel::Red)] {
            active(&mut p).set_colour(colour);
            settle(&mut p);
            let (_, images) = saved(&mut p, true);
            assert_eq!(images.len(), 2);
            for (_, file) in &images {
                for (tag, element) in [
                    (tags::LATERALITY, 0x0060),
                    (tags::IMAGE_LATERALITY, 0x0062),
                    (tags::PATIENT_ORIENTATION, 0x0020),
                    (tags::BURNED_IN_ANNOTATION, 0x0301),
                ] {
                    let wanted = more.iter().find(|m| m.1 == element).map(|m| m.2);
                    let found = file.data_set().get(tag);
                    let found = found.map(|e| e.to_str().unwrap().trim().to_owned());
                    let found = found.filter(|v| !v.is_empty());
                    assert_eq!(found.as_deref(), wanted, "{name} {tag}");
                }
            }
        }
    }
}

struct Packer(Recode);

impl Recoder<Unsuitable> for Packer {
    fn space(&self, from: &Path) -> io::Result<Result<u64, Unsuitable>> {
        self.0.space(from)
    }

    fn write(&self, from: &Path, to: &mut File) -> io::Result<Result<(), Unsuitable>> {
        self.0.write(from, to)
    }
}

/// Compressing takes files away from under everybody who does not say that he reads them.
#[test]
fn files_stay_while_a_series_is_made_of_them() {
    let folder = tempfile::tempdir().unwrap();
    let make = |to: &Path| data::make(to);
    let mut p = with_data(folder.path(), data::STUDIES, make);
    app(&mut p).report = None;
    open(&mut p, "EX-4002");
    let series = named(&mut p, "With contrast");
    show(&mut p, series);
    active(&mut p).set_filter(Some(Kernel::sharpen()), false);
    settle(&mut p);
    let library = library(&mut p);
    // It is read last.
    let images = [library.frame_entries(series).unwrap()[19].image];
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.save_changed(true, s));
    let how = Packer(Recode::Compress);
    let report = library.recode(&images, 0, &how, &AtomicBool::new(false), &|_| {});
    assert_eq!(report.unwrap().done, images.len());
    until(&mut p, "an answer", |a| {
        view(a).unwrap().saving().said.is_some()
    });
    let said = study(&mut p).saving().said.clone().unwrap().unwrap();
    assert!(said.starts_with("20 derived images"), "{said}");
}
