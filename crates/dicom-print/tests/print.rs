//! Against a printer that shares no code with this crate.

#[path = "common/printer.rs"]
mod printer;

use printer::{Manner, TestPrinter, number, text};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use viewer_dicom_print::{
    Color, Done, Error, Failed, FilmSize, Job, Medium, Note, Page, Printed, Printer, Stop, about,
};

const WAIT: Duration = Duration::from_secs(20);

fn never() -> Stop {
    Arc::new(|| false)
}

fn at(printer: &TestPrinter) -> Printer {
    Printer {
        name: "Test".into(),
        host: "127.0.0.1".into(),
        port: printer.port(),
        ae_title: "PRINTER".into(),
        our_ae_title: "TEST-SCU".into(),
        ..Printer::default()
    }
}

/// Every grey there is, and its place.
fn ramp() -> Page {
    Page {
        size: [256, 3],
        dots: (0..3).flat_map(|_| 0..=255).collect(),
        width: None,
        landscape: false,
    }
}

fn all(printer: &Printer, pages: &[Page]) -> Result<Done, Failed> {
    let mut job = Job::open(printer, never())?;
    for page in pages {
        job.page(page.clone())?;
    }
    job.finish(WAIT)
}

#[test]
fn greys_arrive_as_they_are_and_are_said_to_be_presentation_values() {
    let server = TestPrinter::start(Manner::default());
    let printer = Printer {
        copies: 3,
        film: FilmSize::In8_5x11,
        max_density: Some(320),
        configuration: "SMOOTH=2".into(),
        ..at(&server)
    };
    let exact = Page {
        width: Some(123.4567),
        landscape: true,
        ..ramp()
    };
    let done = all(&printer, &[ramp(), exact]).unwrap();
    assert_eq!((done.pages, done.printed), (2, Printed::Done));
    assert_eq!(done.notes, []);

    let films = server.films();
    assert_eq!(films.len(), 2);
    let f = &films[0];
    assert_eq!(f.dots(), ramp().dots);
    assert_eq!(f.size(), [256, 3]);
    assert_eq!(f.lut, "IDENTITY");
    assert_eq!(text(&f.image, &[0x2020_0020]), "NORMAL");
    assert_eq!(number(&f.image, &[0x2020_0010]), Some(1));
    assert_eq!(f.text_of_image(0x0028_0004), "MONOCHROME2");
    let of = [
        0x0028_0002,
        0x0028_0100,
        0x0028_0101,
        0x0028_0102,
        0x0028_0103,
    ];
    assert_eq!(of.map(|t| f.of_image(t).unwrap()), [1, 8, 8, 7, 0]);
    // Only where it has to be of a certain size.
    assert_eq!(text(&f.image, &[0x2020_0030]), "");
    assert_eq!(text(&films[1].image, &[0x2020_0030]), "123.457");
    assert_eq!(text(&films[1].image, &[0x2020_0040]), "FAIL");

    let session = [0x2000_0010, 0x2000_0020, 0x2000_0030, 0x2000_0040];
    let session = session.map(|t| text(&f.session, &[t]));
    assert_eq!(session, ["3", "MED", "BLUE FILM", "PROCESSOR"]);
    let film = [
        0x2010_0040,
        0x2010_0050,
        0x2010_0060,
        0x2010_0100,
        0x2010_0150,
    ];
    let film = film.map(|t| text(&f.film, &[t]));
    assert_eq!(
        film,
        ["PORTRAIT", "8_5INX11IN", "CUBIC", "BLACK", "SMOOTH=2"]
    );
    assert_eq!(text(&films[1].film, &[0x2010_0040]), "LANDSCAPE");
    assert_eq!(number(&f.film, &[0x2010_0130]), Some(320));
    // Light box and room, which the curve of the standard display needs.
    assert_eq!(number(&f.film, &[0x2010_015E]), Some(2000));
    assert_eq!(number(&f.film, &[0x2010_0160]), Some(10));

    // The film that is done is forgotten before the next one.
    let calls = server.calls();
    let place = |name: &str| calls.iter().position(|c| c == name).unwrap();
    assert!(place("print film") < place("delete film"));
    assert_eq!(calls.iter().filter(|c| *c == "create film").count(), 2);
    server.until("release", |s| s.ended() == [0, 1]);
}

#[test]
fn colours_go_in_planes() {
    let server = TestPrinter::start(Manner::default());
    let printer = Printer {
        color: Color::Rgb,
        medium: Medium::Paper,
        ..at(&server)
    };
    let dots = vec![255, 0, 1, 2, 254, 3, 4, 5, 253];
    let page = Page {
        size: [3, 1],
        dots: dots.clone(),
        width: None,
        landscape: false,
    };
    let done = all(&printer, &[page]).unwrap();
    // It has no grey values that anybody could mean differently.
    assert_eq!(done.notes, []);
    let film = &server.films()[0];
    assert!(film.color);
    let raw = &film.image[[0x2020_0111, 0x7FE0_0010].as_slice()];
    assert_eq!(raw, &[255, 2, 4, 0, 254, 5, 1, 3, 253, 0]);
    assert_eq!(film.dots(), dots);
    assert_eq!(film.text_of_image(0x0028_0004), "RGB");
    assert_eq!(film.of_image(0x0028_0006), Some(1));
    assert_eq!(film.of_image(0x0028_0002), Some(3));
    assert_eq!(text(&film.film, &[0x2010_0100]), "WHITE");
    assert_eq!(text(&film.session, &[0x2000_0030]), "PAPER");
}

#[test]
fn printers_that_can_do_less() {
    let server = TestPrinter::start(Manner {
        color: false,
        lut: false,
        jobs: false,
        ..Manner::default()
    });
    let grey = at(&server);
    let done = all(&grey, &[ramp()]).unwrap();
    assert_eq!(done.notes, [Note::OwnGreys]);
    assert_eq!(done.printed, Printed::Unknown);
    assert_eq!(server.films()[0].lut, "");

    let color = Printer {
        color: Color::Rgb,
        ..grey.clone()
    };
    let e = Job::open(&color, never()).err().unwrap();
    assert!(matches!(e.error, Error::NoColor), "{e}");
    assert!(e.to_string().ends_with("No page was printed."), "{e}");

    let known = about(&grey, never()).unwrap();
    assert_eq!((known.grey, known.color, known.lut), (true, false, false));
    assert_eq!(known.model, "Test Printer");
    assert_eq!((known.status.as_str(), known.info.as_str()), ("NORMAL", ""));

    // One that is no printer at all.
    server.set(Manner {
        grey: false,
        color: false,
        ..Manner::default()
    });
    let e = Job::open(&grey, never()).err().unwrap();
    assert!(e.to_string().contains("no DICOM printer"), "{e}");
}

#[test]
fn the_state_of_the_printer() {
    let server = TestPrinter::start(Manner {
        status: ("FAILURE", "FILM JAM"),
        ..Manner::default()
    });
    let e = all(&at(&server), &[ramp()]).unwrap_err();
    assert_eq!(
        e.to_string(),
        "The printer reports a failure: film jam. No page was printed."
    );
    assert_eq!(server.films().len(), 0);

    server.set(Manner {
        status: ("WARNING", "SUPPLY LOW"),
        ..Manner::default()
    });
    let done = all(&at(&server), &[ramp()]).unwrap();
    assert_eq!(done.notes, [Note::Warning("supply low".into())]);

    // It writes what it likes. That is not repeated.
    server.set(Manner {
        status: ("WARNING", "DOE^JANE, 1970"),
        ..Manner::default()
    });
    let done = all(&at(&server), &[ramp()]).unwrap();
    assert_eq!(done.notes, [Note::Warning(String::new())]);
}

#[test]
fn a_failure_in_the_middle_says_what_was_printed() {
    let manner = Manner::default;
    let cases = [
        (
            Manner {
                refuses: Some(("print film", 3, 0xC602)),
                ..manner()
            },
            2,
            false,
            "The printer refuses to print: its queue is full (status C602). Pages 1 to 2 were \
             accepted before that and may be printed; no page after them is.",
        ),
        (
            Manner {
                refuses: Some(("set image", 2, 0xC605)),
                ..manner()
            },
            1,
            false,
            "The printer refuses the page: it has not enough memory for the page (status C605). \
             Page 1 was accepted before that and may be printed; no page after it is.",
        ),
        (
            Manner {
                hangs_up: Some(("set image", 1)),
                ..manner()
            },
            0,
            false,
            "The connection to the printer was lost. No page was printed.",
        ),
        // Nobody knows whether it has heard that.
        (
            Manner {
                hangs_up: Some(("print film", 2)),
                ..manner()
            },
            1,
            true,
            "The connection to the printer was lost. Page 1 was accepted before that. Page 2 may \
             be printed or not: look at the printer.",
        ),
        (
            Manner {
                job_ends: ("FAILURE", "NO RECEIVE MGZ"),
                ..manner()
            },
            1,
            false,
            "The printer could not print a page that it had accepted: no receive mgz. Page 1 was \
             accepted before that and may be printed; no page after it is.",
        ),
        (
            Manner {
                event: Some((3, "SUPPLY EMPTY")),
                ..manner()
            },
            1,
            false,
            "The printer reports a failure: supply empty. Page 1 was accepted before that and \
             may be printed; no page after it is.",
        ),
        // Before anything is on the film.
        (
            Manner {
                refuses: Some(("set image", 1, 0xB609)),
                ..manner()
            },
            0,
            false,
            "The printer would cut off a part of the page. No page was printed.",
        ),
        (
            Manner {
                film: Some("14INX14IN"),
                ..manner()
            },
            0,
            false,
            "The printer would use another film than the one in the preview. No page was printed.",
        ),
    ];
    for (manner, accepted, unsure, says) in cases {
        let server = TestPrinter::start(manner);
        let e = all(&at(&server), &vec![ramp(); 4]).unwrap_err();
        assert_eq!(e.to_string(), says);
        assert_eq!((e.accepted, e.unsure), (accepted, unsure), "{says}");
    }
}

#[test]
fn a_page_in_true_size_is_never_resized() {
    let server = TestPrinter::start(Manner {
        refuses: Some(("set image", 1, 0xB604)),
        ..Manner::default()
    });
    let exact = Page {
        width: Some(200.0),
        ..ramp()
    };
    let e = all(&at(&server), &[exact]).unwrap_err();
    assert!(matches!(e.error, Error::Resized));
    assert_eq!(server.films().len(), 0);
    // Without true size it is only said.
    let done = all(&at(&server), &[ramp()]).unwrap();
    assert_eq!(done.notes, [Note::Resized]);
}

#[test]
fn events_and_long_jobs() {
    let server = TestPrinter::start(Manner {
        event: Some((2, "SUPPLY LOW")),
        job_takes: 3,
        ..Manner::default()
    });
    let done = all(&at(&server), &[ramp(), ramp()]).unwrap();
    assert_eq!(done.notes, [Note::Warning("supply low".into())]);
    assert_eq!(done.printed, Printed::Done);
    let answered = server.calls().into_iter();
    assert_eq!(answered.filter(|c| c == "event was answered").count(), 2);

    server.set(Manner {
        job_takes: usize::MAX,
        ..Manner::default()
    });
    let mut job = Job::open(&at(&server), never()).unwrap();
    job.page(ramp()).unwrap();
    let start = Instant::now();
    let done = job.finish(Duration::from_millis(1200)).unwrap();
    assert_eq!(done.printed, Printed::Working);
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_printer_that_does_not_answer_can_be_left() {
    for (what, accepted, unsure) in [
        ("get printer", 0, false),
        ("set image", 0, false),
        ("print film", 0, true),
    ] {
        let server = TestPrinter::start(Manner {
            sleeps: Some((what, 1)),
            ..Manner::default()
        });
        let flag = Arc::new(AtomicBool::new(false));
        let of_job = Arc::clone(&flag);
        let stop: Stop = Arc::new(move || of_job.load(Ordering::Relaxed));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                server.until(what, |s| s.calls().iter().any(|c| c == what));
                flag.store(true, Ordering::Relaxed);
            });
            let start = Instant::now();
            let run = || {
                let mut job = Job::open(&at(&server), Arc::clone(&stop))?;
                job.page(ramp())
            };
            let e = run().unwrap_err();
            assert!(matches!(e.error, Error::Cancelled), "{what}: {e}");
            assert_eq!((e.accepted, e.unsure), (accepted, unsure), "{what}");
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        });
    }
}

#[test]
fn wrong_settings_and_nobody_there() {
    let server = TestPrinter::start(Manner {
        knows: Some("SOMEBODY"),
        ..Manner::default()
    });
    let says = |printer: &Printer| about(printer, never()).unwrap_err().to_string();
    assert!(says(&at(&server)).contains("does not know our AE title"));
    let printer = at(&server);
    drop(server);
    assert!(says(&printer).contains("cannot be reached"));

    let good = Printer {
        name: "A".into(),
        host: "localhost".into(),
        ae_title: "B".into(),
        ..Printer::default()
    };
    assert_eq!(good.check(), Ok(()));
    type Change = fn(&mut Printer);
    let wrong: [Change; 9] = [
        |p| p.name = " ".into(),
        |p| p.host = "a b".into(),
        |p| p.port = 0,
        |p| p.ae_title = "SEVENTEEN-LETTERS".into(),
        |p| p.our_ae_title.clear(),
        |p| p.copies = 0,
        |p| p.dpi = f64::NAN,
        |p| p.edge = -1.0,
        // 35 million dots are fine, and 200 million are not.
        |p| p.dpi = 1000.0,
    ];
    for change in wrong {
        let mut printer = good.clone();
        change(&mut printer);
        assert!(printer.check().is_err(), "{printer:?}");
    }
}

#[test]
fn a_page_that_is_not_whole_is_not_sent() {
    let server = TestPrinter::start(Manner::default());
    let mut short = ramp();
    short.dots.pop();
    let e = all(&at(&server), &[short]).unwrap_err();
    assert!(matches!(e.error, Error::Page));
    assert_eq!(server.films().len(), 0);
}

/// `PYNETDICOM_PYTHON=… cargo test -p viewer-dicom-print -- --ignored`
#[test]
#[ignore = "needs a Python with pynetdicom and numpy"]
fn another_printer_takes_a_film() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Command, Stdio};
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pynetdicom_printer.py");
    let mut server = Command::new(std::env::var("PYNETDICOM_PYTHON").unwrap())
        .args(["-I", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(server.stdout.take().unwrap());
    let mut port = String::new();
    said.read_line(&mut port).unwrap();
    let printer = Printer {
        name: "Other".into(),
        host: "127.0.0.1".into(),
        port: port.trim().parse().unwrap(),
        ae_title: "PRINTER".into(),
        our_ae_title: "TEST-SCU".into(),
        ..Printer::default()
    };
    let known = about(&printer, never());
    let exact = Page {
        width: Some(200.0),
        ..ramp()
    };
    let done = all(&printer, &[ramp(), exact]);
    drop(server.stdin.take());
    let mut rest = String::new();
    said.read_to_string(&mut rest).unwrap();
    server.wait().unwrap();
    assert!(known.is_ok(), "{known:?}");
    let done = done.unwrap();
    assert_eq!((done.pages, done.printed), (2, Printed::Done));
    let lines: Vec<&str> = rest.lines().collect();
    assert_eq!(
        lines,
        [
            "256 3 MONOCHROME2 None IDENTITY True",
            "256 3 MONOCHROME2 200.000 IDENTITY True"
        ]
    );
}
