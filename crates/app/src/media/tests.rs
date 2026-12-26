//! The tabs for exports and discs, with made-up studies.

use super::export::{Kind as Made, Remark, check_name, size};
use super::*;
use crate::app::App;
use crate::tasks::Message;
use crate::testing::make_test_data::dicom::EXPLICIT;
use crate::testing::make_test_data::media::{image, make};
use crate::testing::*;
use eframe::egui::{Key, OutputCommand, Role};
use egui_kittest::kittest::{NodeT, Queryable};
use std::fs;
use std::ops::ControlFlow;
use tempfile::TempDir;
use viewer_library::StudyQuery;
use viewer_media::{MediaProfile, Request as Export, export};

fn program(folder: &Path) -> Program {
    let mut p = with_data(folder, 3, make);
    app(&mut p).report = None;
    fs::create_dir(folder.join("out")).unwrap();
    p
}

fn ask(p: &mut Program, command: Command) {
    app(p).request(Request::To(Kind::Media, command));
    p.step();
    p.step();
}

fn page(app: &App) -> &ExportPage {
    app.features.media.exports().last().expect("an export").1
}

fn with_page<R>(
    p: &mut Program,
    work: impl FnOnce(&mut ExportPage, &mut FeatureContext) -> R,
) -> R {
    let done = app(p).with_features(|f, cx| {
        let pages = f.media.pages.values_mut().rev();
        let mut exports = pages.filter_map(|p| match p {
            Page::Export(page) => Some(page),
            _ => None,
        });
        work(exports.next().expect("an export"), cx)
    });
    done.expect("the library is open")
}

fn studies(p: &mut Program) -> Vec<StudyId> {
    let library = app(p).library().unwrap();
    let mut rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.sort_by(|a, b| a.patient_id.cmp(&b.patient_id));
    rows.iter().map(|r| r.id).collect()
}

/// An export of everything to the folder `out`, with these choices.
fn run(p: &mut Program, folder: &Path, choose: impl FnOnce(&mut ExportPage)) {
    let all = studies(p);
    ask(p, Command::Export(all));
    with_page(p, |page, cx| {
        page.picked(Purpose::Folder, &folder.join("out"));
        page.name = "set".into();
        choose(page);
        page.start(cx);
        assert_eq!(page.wrong, None);
    });
    until(p, "export", |a| {
        page(a).outcome.is_some() && !page(a).is_running()
    });
}

fn entries(folder: &Path) -> Vec<String> {
    let names = fs::read_dir(folder).unwrap();
    let names = names.map(|e| e.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

fn all_bytes(path: &Path) -> Vec<u8> {
    if path.is_file() {
        return fs::read(path).unwrap();
    }
    let names = entries(path);
    names
        .iter()
        .flat_map(|n| all_bytes(&path.join(n)))
        .collect()
}

fn contains(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

#[test]
fn the_menu_exports_what_is_selected() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    p.get_by_label_contains("EX-7001").click();
    p.step();
    until(&mut p, "series", |a| a.browser.preview().is_some());
    p.get_by_label("Actions").click();
    p.run_steps(2);
    p.get_by_label("Export…").click();
    p.run_steps(2);
    until(&mut p, "sources", |a| page(a).settled());
    let study = studies(&mut p)[1];
    assert_eq!(page(app(&mut p)).what, What::Studies(vec![study]));
    // Who it is about, and how much.
    let date = crate::browser::date("20260702");
    p.get_by_label_contains(&format!("Example, Mixed, {date}, Mixed: 3 files"));
    p.get_by_label("Export of 1 study");
    p.get_by_label("The copies name the patients. Whoever gets them can read that.");
    // Nothing is chosen, and the button says why nothing happens.
    p.get_by_role_and_label(Role::Button, "Export").click();
    p.run_steps(3);
    p.get_by_label("Choose a folder.");
}

#[test]
fn some_series_can_be_exported() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let study = studies(&mut p)[1];
    let series = app(&mut p).library().unwrap().series(study).unwrap();
    let shot = series.iter().find(|s| s.modality == "OT").unwrap().id;
    ask(&mut p, Command::ExportSeries(vec![shot]));
    with_page(&mut p, |page, cx| {
        page.picked(Purpose::Folder, &folder.path().join("out"));
        page.name = "one".into();
        page.start(cx);
    });
    until(&mut p, "export", |a| page(a).outcome.is_some());
    let outcome = page(app(&mut p)).outcome.clone().unwrap();
    assert_eq!((outcome.report.files, outcome.total), (1, 1));
}

#[test]
fn the_report_tells_what_was_left_out_and_names_nobody() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    run(&mut p, folder.path(), |page| {
        page.profile = MediaProfile::GeneralPurposeCd;
    });
    p.run_steps(2);
    let outcome = page(app(&mut p)).outcome.clone().unwrap();
    assert_eq!((outcome.report.files, outcome.total), (27, 28));
    assert_eq!(outcome.count(Remark::LeftOut), 1);
    p.get_by_label("The export is finished, but not everything is in it.");
    p.get_by_label("1 file is left out.");
    p.get_by_label_contains("cannot be converted");
    // The study without a date.
    assert!(outcome.count(Remark::Listed) > 0);
    let text = outcome.text();
    assert!(text.contains("Study Date has no valid value"), "{text}");
    for name in ["Example", "EX-70", "Mixed", "Screenshot", "/"] {
        assert!(!text.contains(name), "{name}: {text}");
    }
    p.get_by_label("Copy report").click();
    p.step();
    let copied = p.output().platform_output.commands.clone();
    let copied = copied
        .iter()
        .any(|c| matches!(c, OutputCommand::CopyText(t) if *t == text));
    p.step();
    assert!(copied);
    p.get_by_label("Report copied");
    let set = folder.path().join("out/set");
    assert_eq!(entries(&set), ["DICOM", "DICOMDIR", "README.TXT"]);
    assert_eq!(
        Dicomdir::open(&set.join("DICOMDIR")).unwrap().found().len(),
        27
    );

    // The same name again: nothing is replaced.
    let before = all_bytes(&set);
    with_page(&mut p, |page, cx| {
        page.begin(cx);
        page.name = "set".into();
    });
    until(&mut p, "room", |a| page(a).settled());
    p.get_by_label_contains("Needs up to");
    with_page(&mut p, |page, cx| page.start(cx));
    until(&mut p, "refusal", |a| page(a).outcome.is_some());
    let refused = page(app(&mut p)).outcome.clone().unwrap();
    assert!(refused.made.is_none() && refused.stopped.unwrap().contains("already"));
    assert!(all_bytes(&set) == before);
}

#[test]
fn a_report_exists_also_when_nothing_can_be_exported() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let study = studies(&mut p)[1];
    let series = app(&mut p).library().unwrap().series(study).unwrap();
    let damaged = series.iter().find(|s| s.modality == "DX").unwrap().id;
    ask(&mut p, Command::ExportSeries(vec![damaged]));
    with_page(&mut p, |page, cx| {
        page.picked(Purpose::Folder, &folder.path().join("out"));
        page.profile = MediaProfile::GeneralPurposeCd;
        page.start(cx);
    });
    until(&mut p, "export", |a| page(a).outcome.is_some());
    let outcome = page(app(&mut p)).outcome.clone().unwrap();
    assert!(outcome.made.is_none() && outcome.count(Remark::LeftOut) == 1);
    p.step();
    p.get_by_label("Nothing was exported.");
    p.get_by_label_contains("cannot be converted");
    assert!(entries(&folder.path().join("out")).is_empty());
}

#[test]
fn passwords_are_checked_and_forgotten() {
    const SECRET: &str = "Correct-Horse-7";
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let all = studies(&mut p);
    ask(&mut p, Command::Export(all));
    let mut wrong = |first: &str, second: &str| {
        with_page(&mut p, |page, cx| {
            page.picked(Purpose::Folder, &folder.path().join("out"));
            page.kind = Made::Zip;
            page.protect = true;
            page.passwords = [first.into(), second.into()];
            page.start(cx);
            assert!(!page.is_running());
            page.wrong.clone().unwrap()
        })
    };
    assert!(wrong("", "").contains("Enter a password"));
    assert!(wrong(SECRET, "Correct-Horse-8").contains("not the same"));
    assert!(wrong("päss", "päss").contains("accents"));
    assert!(entries(&folder.path().join("out")).is_empty());

    // It is not shown, also not to a screen reader.
    with_page(&mut p, |page, _| {
        page.passwords = [SECRET.into(), SECRET.into()]
    });
    p.run_steps(2);
    let shown = |n: egui_kittest::Node| {
        let node = n.accesskit_node();
        let texts = [node.label(), node.value()];
        texts.into_iter().flatten().any(|t| t.contains(SECRET))
    };
    assert!(!p.root().children_recursive().any(shown));
    let saved = app(&mut p).features.media.save().to_string();
    assert!(!saved.contains(SECRET) && !saved.contains("out"));

    with_page(&mut p, |page, cx| {
        page.name = "locked".into();
        page.start(cx);
        assert_eq!(page.passwords, [String::new(), String::new()]);
    });
    until(&mut p, "export", |a| page(a).outcome.is_some());
    let zip = fs::read(folder.path().join("out/locked.zip")).unwrap();
    assert!(!contains(&zip, "Example^") && !contains(&zip, SECRET));
    let outcome = page(app(&mut p)).outcome.clone().unwrap();
    assert!(!outcome.text().contains(SECRET));
    // Without a password the names are in it, compressed or not.
    assert_eq!(outcome.report.files, 28);
}

#[test]
fn de_identified_copies_wait_until_somebody_has_looked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let mapping = folder.path().join("link.txt");
    run(&mut p, folder.path(), |page| {
        page.deidentify = true;
        page.link = true;
        page.picked(Purpose::Mapping, &mapping);
    });
    let out = folder.path().join("out");
    assert_eq!(entries(&out), ["set - not finished"]);
    let outcome = page(app(&mut p)).outcome.clone().unwrap();
    let is = (outcome.count(Remark::LeftOut), outcome.count(Remark::Look));
    assert_eq!((outcome.report.files, is), (27, (1, 1)));
    assert_eq!(outcome.mapping, Some(Ok(())));
    assert!(!fs::read(&mapping).unwrap().is_empty());
    let bytes = all_bytes(&out);
    for text in ["Example", "EX-70", "Mixed", "19750101", "20260702"] {
        assert!(!contains(&bytes, text), "{text}");
    }
    with_page(&mut p, |page, cx| {
        page.finish(cx);
        assert!(!page.may_finish() && !page.is_running());
    });
    p.run_steps(2);
    p.get_by_label_contains("I have looked at these files")
        .click();
    p.run_steps(2);
    p.get_by_label("Finish the export").click();
    until(&mut p, "name", |a| page(a).finished);
    assert_eq!(entries(&out), ["set"]);
}

/// A finished report is a file of its study: a PDF in a DICOM file.
#[test]
fn finished_reports_go_along_with_an_export() {
    use crate::testing::make_test_data::report::pdf;
    use viewer_dicom_core::DicomFile;
    use viewer_report::{Day, NewReport, finish, pdf_of};
    use viewer_roi_store::Software;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 3, |data| {
        let count = make(data)?;
        let image = DicomFile::open(data.join("screenshot.dcm")).unwrap();
        let today = Day::new(2026, 7, 3).unwrap();
        let report = finish(&NewReport {
            image: &image,
            pdf: &pdf("Mixed EX-7001"),
            title: "Report",
            sources: &[],
            before: &[],
            software: &Software {
                name: "Example".into(),
                manufacturer: "Example".into(),
                version: "1".into(),
            },
            now: (today, [9, 30, 0]),
        });
        fs::write(data.join("finished.dcm"), report.unwrap().1)?;
        Ok(count + 1)
    });
    app(&mut p).report = None;
    let reports = |out: &Path| {
        let files = files_in(out);
        let files = files.iter().filter_map(|f| DicomFile::open(f).ok());
        files.filter_map(|f| pdf_of(&f)).collect::<Vec<_>>()
    };
    for (name, profile) in [
        ("all", MediaProfile::KeepAll),
        ("cd", MediaProfile::GeneralPurposeCd),
        ("dvd", MediaProfile::GeneralPurposeJpeg),
    ] {
        let out = folder.path().join(name);
        fs::create_dir_all(out.join("out")).unwrap();
        run(&mut p, &out, |page| page.profile = profile);
        assert_eq!(reports(&out), [pdf("Mixed EX-7001")], "{name}");
    }
    // Nobody can blank the names in a PDF, so it stays away from copies without names.
    let out = folder.path().join("without");
    fs::create_dir_all(out.join("out")).unwrap();
    run(&mut p, &out, |page| page.deidentify = true);
    assert_eq!(reports(&out), Vec::<Vec<u8>>::new());
    assert!(!contains(&all_bytes(&out), "EX-7001"));
}

fn files_in(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_owned()];
    }
    let names = entries(path);
    names.iter().flat_map(|n| files_in(&path.join(n))).collect()
}

#[test]
fn the_library_and_strange_names_are_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    run(&mut p, folder.path(), |page| {
        page.picked(Purpose::Folder, &folder.path().join("library"));
    });
    let outcome = page(app(&mut p)).outcome.clone().unwrap();
    assert!(outcome.stopped.unwrap().contains("belongs to the library"));
    assert!(!folder.path().join("library/set").exists());

    for good in ["DICOM 2026-12-24 10.15", "Müller", "com12", "a.b"] {
        assert_eq!(check_name(good), Ok(()), "{good}");
    }
    let long = "x".repeat(101);
    for bad in [
        "", ".", "..", "../x", "a\\b", "C:x", "nul", "Com1.x", "x.", "x ", "a\nb", &long,
    ] {
        assert!(check_name(bad).is_err(), "{bad}");
    }
    assert_eq!(
        [size(0), size(1536), size(5 << 30)],
        ["0 bytes", "1.5 KB", "5.0 GB"]
    );
}

#[test]
fn a_cancelled_export_leaves_nothing_and_says_so_in_a_new_tab() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let all = studies(&mut p);
    ask(&mut p, Command::Export(all));
    p.step();
    let tab = FeatureTab(Kind::Media, 1);
    with_page(&mut p, |page, cx| {
        page.picked(Purpose::Folder, &folder.path().join("out"));
        page.start(cx);
        page.cancel();
    });
    app(&mut p).request(Request::Close(tab));
    until(&mut p, "report", |a| a.feature_window(tab).is_some());
    p.run_steps(2);
    let outcome = page(app(&mut p)).outcome.clone().unwrap();
    assert!(outcome.stopped.unwrap().contains("Cancelled"));
    p.get_by_label("Nothing was exported.");
    assert!(entries(&folder.path().join("out")).is_empty());
    assert_eq!(app(&mut p).features.media.closing(), None);
    // With its report seen, it goes.
    app(&mut p).request(Request::Close(tab));
    assert!(app(&mut p).features.media.pages.is_empty());
}

#[test]
fn a_new_start_of_the_program_tells_what_became_of_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    run(&mut p, folder.path(), |page| {
        page.profile = MediaProfile::GeneralPurposeCd;
    });
    let saved = app(&mut p).features.media.save();
    let text = saved.to_string();
    assert!(
        text.contains("27 files") && text.contains("1 left out"),
        "{text}"
    );
    assert!(
        !text.contains("Example") && !text.contains("set\""),
        "{text}"
    );
    let what = page(app(&mut p)).what.clone();
    app(&mut p).with_features(|f, cx| {
        f.media.pages.clear();
        f.media.restore(&saved, cx);
    });
    assert_eq!(page(app(&mut p)).what, what);
    p.run_steps(2);
    p.get_by_label_contains("1 left out");
}

// Discs

/// Patient 7010 with a study of two series with 4 images each, and patient 7011 with 2 images.
fn disc() -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    let mut sources = Vec::new();
    for (study, series, n) in [(7010, 1, 4), (7010, 2, 4), (7011, 1, 2)] {
        for i in 1..=n {
            let path = folder.path().join(format!("{study}-{series}-{i}"));
            let name = format!("Disc{study}");
            fs::write(&path, image(study, series, i, &name).bytes(EXPLICIT)).unwrap();
            sources.push(path);
        }
    }
    let request = Export {
        sources: sources.clone(),
        target: folder.path().join("disc"),
        ..Export::default()
    };
    export(&request, None, &mut |_| ControlFlow::Continue(())).unwrap();
    for source in sources {
        fs::remove_file(source).unwrap();
    }
    folder
}

fn on_disc(folder: &TempDir, name: &str) -> PathBuf {
    folder.path().join("disc/DICOM/P0000001").join(name)
}

fn empty_program(folder: &Path) -> Program {
    let mut p = start(folder.join("library"), Vec::new());
    until(&mut p, "library", App::library_open);
    p
}

fn read(p: &mut Program) {
    until(p, "disc", |a| {
        let pages = a.features.media.pages.values();
        let mut discs = pages.filter(|p| matches!(p, Page::Import(d) if d.settled()));
        discs.next().is_some()
    });
    p.run_steps(2);
}

fn imported(p: &mut Program) -> (u64, u64, u64) {
    until(p, "import", |a| a.report.is_some());
    let s = app(p).report.take().unwrap().summary;
    (s.imported, s.duplicates, s.failed)
}

#[test]
fn only_what_is_ticked_is_imported() {
    let disc = disc();
    let folder = tempfile::tempdir().unwrap();
    // One is missing, one entry leads out of the folder to a file that exists, and one file is
    // not named.
    fs::rename(
        on_disc(&disc, "S0000001/R0000002/I0000002"),
        disc.path().join("disc/extra"),
    )
    .unwrap();
    let path = disc.path().join("disc/DICOMDIR");
    let mut bytes = fs::read(&path).unwrap();
    let id = b"DICOM\\P0000001\\S0000001\\R0000001\\I0000003";
    let at = bytes.windows(id.len()).position(|w| w == id).unwrap();
    bytes[at..at + 6].copy_from_slice(b"..\\..\\");
    fs::write(&path, bytes).unwrap();
    let outside = disc.path().join("P0000001/S0000001/R0000001");
    fs::create_dir_all(&outside).unwrap();
    fs::copy(
        on_disc(&disc, "S0000001/R0000001/I0000003"),
        outside.join("I0000003"),
    )
    .unwrap();

    let mut p = empty_program(folder.path());
    app(&mut p).send(Message::Picked(vec![disc.path().join("disc")]));
    read(&mut p);
    p.get_by_label_contains("2 files that the DICOMDIR names cannot be imported");
    p.get_by_label_contains("could lead out of the folder");
    p.get_by_label_contains("is not there");
    // The file behind the unsafe entry is not named any more, so it is offered with the other.
    p.get_by_label_contains("Also 2 DICOM files that the DICOMDIR does not name");
    p.get_by_label("Import 8 files");
    // Nothing was imported so far.
    assert!(app(&mut p).importing().is_none() && app(&mut p).browser.total() == Some(0));

    // The first series, and then its patient, which is half ticked now.
    p.get_by_label_contains("CT, series 1, Part 1: 3 files, 1 missing")
        .click();
    p.run_steps(2);
    p.get_by_label("Import 5 files");
    p.get_by_label_contains("ID EX-7011").click();
    p.run_steps(2);
    p.get_by_label("Import 3 files").click();
    assert_eq!(imported(&mut p), (3, 0, 0));
    until(&mut p, "list", |a| a.browser.total() == Some(1));
    assert_eq!(app(&mut p).browser.row(0).unwrap().patient_id, "EX-7010");
    assert_eq!(app(&mut p).feature_window(FeatureTab(Kind::Media, 1)), None);

    // Again, by dropping it, with what the DICOMDIR does not name.
    app(&mut p).request(Request::To(
        Kind::Media,
        Command::ReadMedia(vec![disc.path().join("disc")]),
    ));
    read(&mut p);
    p.get_by_label("Tick none").click();
    p.run_steps(2);
    p.get_by_label_contains("Also 2 DICOM files").click();
    p.run_steps(2);
    p.get_by_label("Import 2 files").click();
    assert_eq!(imported(&mut p), (2, 0, 0));
}

#[test]
fn a_folder_without_a_dicomdir_is_imported_as_before() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    make(&data).unwrap();
    let mut p = empty_program(folder.path());
    app(&mut p).send(Message::Picked(vec![data.clone()]));
    assert_eq!(imported(&mut p), (28, 0, 0));
    assert!(app(&mut p).features.media.pages.is_empty());
    // A single file as well.
    ask(&mut p, Command::ReadMedia(vec![data.join("undated.dcm")]));
    assert_eq!(imported(&mut p), (0, 1, 0));
    // One that is gone is explained by the import.
    ask(&mut p, Command::ReadMedia(vec![data.join("gone")]));
    until(&mut p, "import", |a| a.report.is_some());
}

#[test]
fn a_broken_dicomdir_does_not_keep_the_files_away() {
    let disc = disc();
    let folder = tempfile::tempdir().unwrap();
    fs::write(disc.path().join("disc/DICOMDIR"), "not DICOM").unwrap();
    let mut p = empty_program(folder.path());
    // The DICOMDIR itself may be chosen too.
    ask(
        &mut p,
        Command::ReadMedia(vec![disc.path().join("disc/DICOMDIR")]),
    );
    read(&mut p);
    p.get_by_label_contains("The DICOMDIR cannot be used");
    p.get_by_label("Import the whole folder").click();
    assert_eq!(imported(&mut p), (10, 0, 0));
}

#[test]
fn leaving_the_choice_imports_nothing() {
    let disc = disc();
    let folder = tempfile::tempdir().unwrap();
    let mut p = empty_program(folder.path());
    ask(&mut p, Command::ReadMedia(vec![disc.path().join("disc")]));
    read(&mut p);
    p.get_by_label("Tick none").click();
    p.run_steps(2);
    let button = p.get_by_label("Import 0 files");
    assert!(button.accesskit_node().is_disabled());
    p.key_press(Key::Enter);
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(app(&mut p).features.media.pages.is_empty());
    assert!(app(&mut p).importing().is_none() && app(&mut p).report.is_none());
}

#[test]
fn only_the_folder_of_the_export_is_shown() {
    fn note(folder: &Path, _: &mut dyn FnMut()) -> Result<(), String> {
        assert!(folder.is_dir());
        Err(format!("shown: {}", folder.display()))
    }
    let folder = tempfile::tempdir().unwrap();
    let out = std::path::absolute(folder.path().join("out")).unwrap();
    let mut p = program(folder.path());
    app(&mut p).features.media.opener = note;
    for (kind, shown) in [(Made::Folder, out.join("set")), (Made::Zip, out.clone())] {
        run(&mut p, folder.path(), |page| page.kind = kind);
        until(&mut p, "name", |a| page(a).settled());
        p.run_steps(2);
        p.get_by_label("Show in folder").click();
        until(&mut p, "folder", |a| a.trouble.is_some());
        let told = app(&mut p).trouble.take().unwrap();
        assert_eq!(told, format!("shown: {}", shown.display()));
    }
    // Neither what is gone nor a link.
    fs::remove_file(out.join("set.zip")).unwrap();
    p.run_steps(2);
    p.get_by_label("Show in folder").click();
    p.run_steps(3);
    p.get_by_label("The export is not there any more.");
    assert_eq!(app(&mut p).trouble, None);
}

/// A copy of the disc of [`disc`], with this name in the folder.
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for name in entries(from) {
        let (from, to) = (from.join(&name), to.join(&name));
        match from.is_dir() {
            true => copy(&from, &to),
            false => drop(fs::copy(&from, &to).unwrap()),
        }
    }
}

#[test]
fn a_disc_is_found_among_several_paths_and_one_level_below() {
    let disc = disc();
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join("in").join(name);
    copy(&disc.path().join("disc"), &at("one"));
    copy(&disc.path().join("disc"), &at("box/two"));
    copy(&disc.path().join("disc"), &at("deep/er/three"));
    make(&at("plain")).unwrap();
    let mut always = || true;
    let paths = ["one", "box", "deep", "plain"].map(at);
    let looked = look_at(paths.to_vec(), &mut always).unwrap();
    let expected = Looked {
        plain: vec![at("deep"), at("plain")],
        dicomdirs: vec![at("one/DICOMDIR")],
        above: vec![(at("box"), vec![at("box/two/DICOMDIR")])],
    };
    assert_eq!(looked, expected);
    // Everything that is on a disc is that disc.
    let all = ["one/DICOM", "one/DICOMDIR", "one/README.TXT"].map(at);
    let looked = look_at(all.to_vec(), &mut always).unwrap();
    assert_eq!(looked.dicomdirs, [at("one/DICOMDIR")]);
    assert!(looked.plain.is_empty() && looked.above.is_empty());
    assert_eq!(look_at(paths.to_vec(), &mut || false), None);

    // From the command line.
    let mut p = empty_program(folder.path());
    app(&mut p).import_at_start(vec![at("box"), at("plain")], false);
    assert_eq!(imported(&mut p), (28, 0, 0));
    read(&mut p);
    p.get_by_label_contains("There is no DICOMDIR here, but one in 1 folder below");
    p.get_by_label("Choose from two").click();
    p.run_steps(2);
    until(&mut p, "second tab", |a| a.features.media.pages.len() == 2);
    read(&mut p);
    until(&mut p, "disc", |a| a.features.media.settled());
    p.run_steps(2);
    p.get_by_label("Import 10 files").click();
    assert_eq!(imported(&mut p), (10, 0, 0));
    // A script does not stop to ask.
    app(&mut p).import_at_start(vec![at("one")], true);
    assert_eq!(imported(&mut p), (0, 10, 0));
}

#[test]
fn reading_a_disc_stops_with_its_tab() {
    let disc = disc();
    let folder = tempfile::tempdir().unwrap();
    let mut p = empty_program(folder.path());
    let stop = Arc::new(AtomicBool::new(false));
    let of_page = Arc::clone(&stop);
    app(&mut p).with_features(|f, cx| {
        let folder = disc.path().join("disc");
        let page = |n| ImportPage::new(n, folder, of_page);
        f.media.open_import(page, cx);
    });
    p.run_steps(3);
    p.get_by_label_contains("Reading the DICOMDIR");
    assert!(!stop.load(Ordering::Relaxed));
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(stop.load(Ordering::Relaxed));
    assert!(app(&mut p).features.media.pages.is_empty());
    // Before it is known whether there is one.
    ask(&mut p, Command::ReadMedia(vec![disc.path().join("disc")]));
    app(&mut p).features.media.stop_looking();
    p.run_steps(5);
    assert!(app(&mut p).importing().is_none() && app(&mut p).report.is_none());
}

#[test]
fn a_made_up_date_is_no_date() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    run(&mut p, folder.path(), |_| {});
    let set = folder.path().join("out/set");
    ask(&mut p, Command::ReadMedia(vec![set]));
    read(&mut p);
    p.get_by_label("No date: 1 file");
    let old = p.query_by_label_contains("1900");
    assert!(old.is_none());
}
