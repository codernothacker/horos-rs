//! LibreOffice, and what is read from a PDF. Everything is made up.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use common::{keep, pdf, study};
use viewer_report::*;

const YES: Compared = Compared::Text {
    name: Found::Yes,
    id: Found::Yes,
};

/// None is an error where one must be installed.
fn office() -> Option<Office> {
    let office = Office::find();
    let must = std::env::var_os("VIEWER_REQUIRE_OFFICE").is_some();
    assert!(office.is_some() || !must, "no LibreOffice");
    if office.is_none() {
        println!("skipped: no LibreOffice");
    }
    office
}

fn report(folder: &Path) -> PathBuf {
    let fields = study_fields(
        &study(),
        24,
        Day::new(2026, 12, 24).unwrap(),
        DateFormat::default(),
    );
    let content = Content {
        fields,
        ..Content::default()
    };
    let odt = fill(&default_template().unwrap(), &content).unwrap().odt;
    let path = folder.join("Ein Bericht – 1.odt");
    std::fs::write(&path, odt).unwrap();
    path
}

#[test]
fn text_of_a_plain_pdf() {
    let image = study();
    let compared = |text: &str| compare(&pdf(text), &image);
    assert_eq!(compared("Example, Ann EX-1"), YES);
    assert!(YES.agrees());
    let other = compared("Example, Anne EX-12");
    assert_eq!(
        other,
        Compared::Text {
            name: Found::No,
            id: Found::No
        }
    );
    assert!(!other.agrees() && !compared("Example, Ann").agrees());
    // A bracket and a code, and nothing that can be read.
    assert_eq!(compared("\\(Example\\) \\101nn EX-1"), YES);
    assert_eq!(compared(" . "), Compared::NoText);
    let mut locked = pdf("Example, Ann EX-1");
    locked.extend(b"trailer<</Encrypt 9 0 R>>%%EOF");
    assert_eq!(compare(&locked, &image), Compared::NoText);
}

#[test]
fn hostile_pdfs_come_to_an_end() {
    let image = study();
    let good = pdf("Example, Ann EX-1");
    for at in 0..good.len() {
        for flip in [0x01, 0x20, 0x80] {
            let mut bytes = good.clone();
            bytes[at] ^= flip;
            compare(&bytes, &image);
        }
        compare(&good[..at], &image);
    }
    let page = "1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Kids[2 0 R 3 0 R 3 0 R]>>endobj \
         3 0 obj<</Contents 4 0 R/Resources 5 0 R>>endobj ";
    let cases = [
        // Things that are inside of themselves.
        format!(
            "{page}5 0 obj<</XObject<</A 4 0 R>>>>endobj 4 0 obj<</Subtype/Form>>stream\n/A Do /A Do endstream"
        ),
        format!("{page}5 0 obj 5 0 R endobj 4 0 obj 4 0 R endobj"),
        "1 0 obj ".to_owned() + &"[".repeat(1 << 20),
        "1 0 obj ".to_owned() + &"<</A".repeat(1 << 18),
        "1 0 obj<<>>stream ".repeat(1 << 16),
        "1 0 obj (".repeat(1 << 12),
        // A table for a font with every code there is.
        format!(
            "{page}5 0 obj<</Font<</F 6 0 R>>>>endobj 6 0 obj<</ToUnicode 7 0 R>>endobj \
             4 0 obj<<>>stream\n/F 1 Tf (a) Tj endstream 7 0 obj<<>>stream\n{}endstream",
            "<0000><FFFFFFFF><0041><0000><FFFF><0041>endbfrange ".repeat(1 << 12)
        ),
    ];
    for case in cases {
        let started = Instant::now();
        compare(case.as_bytes(), &image);
        let name: String = case.chars().take(60).collect();
        assert!(started.elapsed() < Duration::from_secs(20), "{name}");
    }
    // 1 GB of zeros in 1 MB.
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    for _ in 0..1 << 10 {
        std::io::Write::write_all(&mut packed, &[0; 1 << 20]).unwrap();
    }
    let packed = packed.finish().unwrap();
    let mut bomb =
        format!("{page}5 0 obj<<>>endobj 4 0 obj<</Filter/FlateDecode>>stream\n").into_bytes();
    bomb.extend(packed);
    bomb.extend(b"\nendstream endobj");
    assert_eq!(compare(&bomb, &image), Compared::NoText);
}

#[test]
fn libreoffice_makes_a_pdf_of_the_right_patient() {
    let Some(office) = office() else { return };
    let folder = tempfile::tempdir().unwrap();
    let document = report(folder.path());
    let before = std::fs::read(&document).unwrap();
    let never = AtomicBool::new(false);

    // Somebody else's LibreOffice goes on.
    let mut other = open_office(
        &folder.path().join("other"),
        &["--accept=pipe,name=viewer-test;urp;".as_ref()],
    );
    std::thread::sleep(Duration::from_secs(10));
    let runs = other.try_wait().unwrap().is_none();

    let work = folder.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let made = office.convert(&document, &work, TIME_LIMIT, &never);
    let still = other.try_wait().unwrap().is_none();
    kill_office(other);
    let made = made.unwrap();
    keep("office.pdf", &made);
    assert_eq!(compare(&made, &study()), YES);
    assert!(runs && still, "{runs} {still}");
    // The document is as it was, and nothing is left.
    assert!(std::fs::read(&document).unwrap() == before);
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);

    let stranger = common::dicom(&[
        (8, 5, "CS", b"ISO_IR 192"),
        (0x10, 0x10, "PN", b"Sample^Ann"),
        (0x10, 0x20, "LO", b"EX-2"),
    ]);
    assert!(!compare(&made, &stranger).agrees());

    std::fs::write(&document, b"no document").unwrap();
    let refused = office.convert(&document, &work, TIME_LIMIT, &never);
    // It takes such a file for plain text, so it may also make a PDF of that.
    if let Ok(made) = refused {
        assert!(!compare(&made, &study()).agrees());
    }
}

/// A LibreOffice with settings of its own, as if the user had started it.
fn open_office(profile: &Path, args: &[&std::ffi::OsStr]) -> std::process::Child {
    let program = ["ProgramFiles", "ProgramW6432"].map(std::env::var_os);
    let program = program.into_iter().flatten().map(PathBuf::from);
    let program = program.map(|p| p.join("LibreOffice/program/soffice.exe"));
    let program = program.chain(["/usr/bin/soffice".into()]);
    let profile = profile.to_string_lossy().replace('\\', "/");
    let profile = format!("file:///{}", profile.trim_start_matches('/'));
    let mut command = Command::new(program.into_iter().find(|p| p.is_file()).unwrap());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command
        .arg(format!("-env:UserInstallation={profile}"))
        .args(["--headless", "--norestore"])
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// Ends it as a crash would. It has started another program.
fn kill_office(mut office: std::process::Child) {
    let id = office.id().to_string();
    let done = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/T", "/F", "/PID", &id])
            .output()
    } else {
        let group = format!("-{id}");
        Command::new("/bin/kill")
            .args(["-9", "--", &group])
            .output()
    };
    done.unwrap();
    let _ = office.wait();
}

#[test]
fn a_document_that_libreoffice_has_open_is_not_ready() {
    if office().is_none() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let odt = std::fs::read(report(folder.path())).unwrap();
    let subject = Subject {
        study_instance_uid: "1.2.3.4".into(),
        patient_id: "EX-1".into(),
    };
    let drafts = Drafts::new(folder.path().join("drafts"));
    let mut draft = drafts.create(subject, &odt).unwrap();
    assert_eq!(draft.in_use().unwrap(), InUse::No);
    let document = draft.document();
    let other = open_office(&folder.path().join("other"), &[document.as_os_str()]);
    let started = Instant::now();
    let mut seen = InUse::No;
    while seen == InUse::No && started.elapsed() < Duration::from_secs(90) {
        std::thread::sleep(Duration::from_millis(200));
        seen = draft.in_use().unwrap();
    }
    let refused = draft.ready(false);
    kill_office(other);
    println!("{seen:?} {refused:?}");
    assert_ne!(seen, InUse::No);
    assert!(matches!(
        refused,
        Err(DraftError::Open | DraftError::PerhapsOpen)
    ));
    // It was killed, so its lock file is still there, and the user has to say so.
    let started = Instant::now();
    while draft.in_use().unwrap() == InUse::Yes && started.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(matches!(draft.ready(false), Err(DraftError::PerhapsOpen)));
    assert_eq!(draft.ready(true).unwrap().number, 1);
}

/// A program that never ends, with another one that it has started.
#[test]
fn a_program_that_hangs_is_ended() {
    let folder = tempfile::tempdir().unwrap();
    let document = report(folder.path());
    let beat = folder.path().join("beat");
    let (name, script) = if cfg!(windows) {
        let beat = beat.display();
        let inner =
            format!("for /l %%i in (1,1,1000) do (echo x>>\"{beat}\"& ping -n 2 127.0.0.1 >nul)");
        (
            "hang.cmd",
            format!(
                "@echo off\r\nif \"%~1\"==\"inner\" goto inner\r\ncmd /c \"%~f0\" inner\r\nexit\r\n:inner\r\n{inner}\r\n"
            ),
        )
    } else {
        let beat = beat.display();
        (
            "hang",
            format!("#!/bin/sh\n(while true; do echo x >> '{beat}'; sleep 0.3; done) &\nwait\n"),
        )
    };
    let program = folder.path().join(name);
    std::fs::write(&program, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let office = Office::at(&program).unwrap();
    let work = folder.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let limit = Duration::from_secs(4);
    let never = AtomicBool::new(false);
    let started = Instant::now();
    let ended = office.convert(&document, &work, limit, &never);
    assert!(matches!(ended, Err(OfficeError::TooLong)), "{ended:?}");
    assert!(started.elapsed() < Duration::from_secs(30));
    let size = || std::fs::metadata(&beat).unwrap().len();
    let last = size();
    assert!(last > 0);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(size(), last, "it still runs");
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);

    let cancelled = office.convert(&document, &work, limit, &AtomicBool::new(true));
    assert!(matches!(cancelled, Err(OfficeError::Cancelled)));
}
