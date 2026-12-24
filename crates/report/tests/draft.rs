//! Reports in the hands of a word processor, and of a computer that stops.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use viewer_report::*;

const FOLDER: &str = "VIEWER_REPORT_KILL";

fn subject() -> Subject {
    Subject {
        study_instance_uid: "1.2.3.4".into(),
        patient_id: "EX-1".into(),
    }
}

/// A document that says `state N`.
fn odt(n: u32) -> Vec<u8> {
    let content = Content {
        fields: [("institutionName".to_owned(), format!("state {n}"))].into(),
        ..Content::default()
    };
    fill(&default_template().unwrap(), &content).unwrap().odt
}

fn state(path: &Path) -> Option<u32> {
    let file = std::fs::File::open(path).unwrap();
    let mut text = String::new();
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let read = zip.by_name("content.xml").ok()?.read_to_string(&mut text);
    read.ok()?;
    let from = text.find("state ")? + 6;
    text[from..].split('<').next()?.parse().ok()
}

/// Looks after this many milliseconds.
struct Clock(Instant);

impl Clock {
    fn look(&mut self, draft: &mut Draft, after: u64) -> State {
        self.0 += Duration::from_millis(after);
        draft.look(self.0)
    }

    fn kept(&mut self, draft: &mut Draft) -> Kept {
        self.look(draft, 0);
        match self.look(draft, 700) {
            State::Kept(kept) => kept,
            other => panic!("{other:?}"),
        }
    }
}

fn start(folder: &Path) -> (Draft, Clock) {
    let draft = Drafts::new(folder).create(subject(), &odt(0)).unwrap();
    (draft, Clock(Instant::now()))
}

/// As word processors save: a new file takes the place of the old one.
fn save(draft: &Draft, bytes: &[u8]) {
    let new = draft.folder().join("~WRD0001.tmp");
    std::fs::write(&new, bytes).unwrap();
    std::fs::rename(new, draft.document()).unwrap();
}

#[test]
fn each_saved_state_is_kept_once() {
    let folder = tempfile::tempdir().unwrap();
    let (mut draft, mut clock) = start(folder.path());
    assert_eq!(clock.kept(&mut draft).number, 1);
    for n in 1..4 {
        save(&draft, &odt(n));
        // Not at once.
        assert_eq!(clock.look(&mut draft, 0), State::Changing);
        assert_eq!(clock.look(&mut draft, 300), State::Changing);
        let kept = clock.kept(&mut draft);
        assert_eq!((kept.number, kept.whole), (n + 1, true));
        assert_eq!(state(&kept.path), Some(n));
        // Saved again without a change.
        save(&draft, &odt(n));
        assert_eq!(clock.kept(&mut draft), kept);
    }
    // The same after a new start.
    let Listed { mut drafts, bad } = Drafts::new(folder.path()).list().unwrap();
    assert!(bad.is_empty() && drafts.len() == 1);
    assert_eq!(drafts[0].kept(), draft.kept());
    assert_eq!(drafts[0].subject(), &subject());
    assert_eq!(clock.kept(&mut drafts[0]).number, 4);
    assert!(!format!("{:?}", drafts[0]).contains("EX-1"));
}

#[test]
fn a_half_written_document_is_never_taken() {
    let folder = tempfile::tempdir().unwrap();
    let (mut draft, mut clock) = start(folder.path());
    let new = odt(1);
    for cut in [0, 1, new.len() / 2, new.len() - 1] {
        std::fs::write(draft.document(), &new[..cut]).unwrap();
        clock.look(&mut draft, 0);
        for _ in 0..9 {
            assert_eq!(clock.look(&mut draft, 1000), State::Changing, "{cut}");
        }
        assert!(matches!(draft.ready(false), Err(DraftError::NotWhole(_))));
        draft.look_last().unwrap();
        assert_eq!(draft.kept().len(), 1);
    }
    // Written over in place, so that the end is there before the middle.
    let mut holes = new.clone();
    let middle = new.len() / 3;
    holes[middle..middle + 200].fill(0);
    std::fs::write(draft.document(), &holes).unwrap();
    clock.look(&mut draft, 0);
    assert_eq!(clock.look(&mut draft, 1000), State::Changing);
    assert!(draft.ready(false).is_err());
    std::fs::write(draft.document(), &new).unwrap();
    let kept = clock.kept(&mut draft);
    assert_eq!((kept.number, state(&kept.path)), (2, Some(1)));

    // When it stays damaged it is kept too, but does not count.
    std::fs::write(draft.document(), &holes).unwrap();
    clock.look(&mut draft, 0);
    let State::Kept(kept) = clock.look(&mut draft, 11_000) else {
        panic!()
    };
    assert_eq!((kept.number, kept.whole), (3, false));
    assert!(std::fs::read(&kept.path).unwrap() == holes);
    assert!(draft.ready(false).is_err());
    assert!(matches!(draft.go_back(3, false), Err(DraftError::NoCopy)));
    draft.go_back(2, false).unwrap();
    assert_eq!(state(&draft.document()), Some(1));
    assert_eq!(state(&draft.ready(false).unwrap().path), Some(1));
    // What was there before going back is still kept.
    assert!(std::fs::read(&kept.path).unwrap() == holes);
}

#[test]
fn an_open_document_is_not_finished() {
    let folder = tempfile::tempdir().unwrap();
    let (mut draft, _) = start(folder.path());
    assert_eq!(draft.in_use().unwrap(), InUse::No);
    let name = draft.document().file_name().unwrap().to_owned();
    let name = name.into_string().unwrap();
    for lock in [format!(".~lock.{name}#"), format!("~${}", &name[2..])] {
        let lock = draft.folder().join(lock);
        std::fs::write(&lock, "someone").unwrap();
        assert_eq!(draft.in_use().unwrap(), InUse::Perhaps);
        assert!(matches!(draft.ready(false), Err(DraftError::PerhapsOpen)));
        assert!(draft.go_back(1, false).is_err());
        // The user knows that a crash has left it.
        assert_eq!(draft.ready(true).unwrap().number, 1);
        std::fs::remove_file(lock).unwrap();
    }
    if cfg!(windows) {
        let open = std::fs::File::open(draft.document()).unwrap();
        assert_eq!(draft.in_use().unwrap(), InUse::Yes);
        for is_closed in [false, true] {
            assert!(matches!(draft.ready(is_closed), Err(DraftError::Open)));
        }
        drop(open);
    }
    // What was saved a moment ago is used, not the last copy.
    save(&draft, &odt(7));
    let kept = draft.ready(false).unwrap();
    assert_eq!((kept.number, state(&kept.path)), (2, Some(7)));
}

#[test]
fn nothing_is_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let (mut draft, mut clock) = start(folder.path());
    std::fs::remove_file(draft.document()).unwrap();
    clock.look(&mut draft, 0);
    assert_eq!(clock.look(&mut draft, 700), State::Missing);
    assert!(matches!(draft.ready(false), Err(DraftError::Missing)));
    draft.go_back(1, false).unwrap();
    assert_eq!(state(&draft.document()), Some(0));

    let to = draft.discard().unwrap();
    assert!(to.join("copies/0001.odt").is_file());
    let drafts = Drafts::new(folder.path());
    assert!(drafts.list().unwrap().drafts.is_empty());

    // Damaged notes, and those of a later version, are told and left alone.
    for (json, newer) in [("{", false), ("{\"format\": 2, \"x\": 1}", true)] {
        let folder = drafts.create(subject(), &odt(0)).unwrap();
        let folder = folder.folder().to_owned();
        std::fs::write(folder.join("report.json"), json).unwrap();
        let bad = drafts.list().unwrap().bad;
        let (path, why) = bad.iter().find(|b| b.0 == folder).unwrap();
        assert_eq!(matches!(why, DraftError::Newer), newer, "{why}");
        assert!(path.join("copies/0001.odt").is_file());
    }
}

#[test]
fn a_watch_tells_and_ends() {
    let folder = tempfile::tempdir().unwrap();
    let (draft, _) = start(folder.path());
    let (sender, told) = std::sync::mpsc::channel();
    let mut watch = Watch::start(move |d, s| drop(sender.send((d.id().to_owned(), s)))).unwrap();
    let draft = watch.add(draft);
    let id = draft.lock().id().to_owned();
    let wait = |id: &str, number| {
        let kept = |s: &State| matches!(s, State::Kept(k) if k.number == number);
        while !matches!(told.recv_timeout(Duration::from_secs(20)).unwrap(), (i, s) if i == id && kept(&s))
        {
        }
    };
    wait(&id, 1);
    save(&draft.lock(), &odt(1));
    wait(&id, 2);
    // Another one.
    let other = Drafts::new(folder.path())
        .create(subject(), &odt(7))
        .unwrap();
    let name = other.id().to_owned();
    let other = watch.add(other);
    wait(&name, 1);
    save(&other.lock(), &odt(8));
    wait(&name, 2);
    watch.remove(&other);
    // Saved just before the end of the program.
    save(&draft.lock(), &odt(2));
    watch.end();
    while !watch.has_ended() {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(state(&draft.lock().kept().last().unwrap().path), Some(2));
}

/// Kills a process that saves, again and again at another moment.
#[test]
fn nothing_is_lost_when_the_program_is_killed() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("b")).unwrap();
    let mut last = 0;
    for round in 0..25u64 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["killed_child", "--exact", "--ignored", "--nocapture"])
            .env(FOLDER, folder.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        let number = |line: String| -> Option<u32> {
            let (_, n) = line.split_once("kept ")?;
            n.trim_end_matches('.').parse().ok()
        };
        // It works.
        let first = loop {
            let line = lines.recv_timeout(Duration::from_secs(60)).unwrap();
            if let Some(n) = number(line) {
                break n;
            }
        };
        std::thread::sleep(Duration::from_millis(round * 7 % 60));
        child.kill().unwrap();
        child.wait().unwrap();
        reader.join().unwrap();
        // Everything that it said to have kept is there.
        let said = lines.try_iter().filter_map(number).max();
        let said = said.unwrap_or(first);
        assert!(said > last, "{said} after {last}");
        last = said;
        let Listed { mut drafts, bad } = Drafts::new(folder.path().join("a")).list().unwrap();
        assert!(bad.is_empty(), "{bad:?}");
        let draft = &mut drafts[0];
        let states: Vec<_> = draft.kept().iter().map(|k| state(&k.path)).collect();
        assert!(draft.kept().iter().all(|k| k.whole));
        assert!(states.iter().all(Option::is_some), "{states:?}");
        assert!(states.contains(&Some(last)), "{last}: {states:?}");
        let numbers = draft.kept().iter().map(|k| k.number);
        assert!(numbers.eq(1..=states.len() as u32));
        // Reports that were just started are there as a whole or not at all.
        let Listed { drafts: new, bad } = Drafts::new(folder.path().join("b")).list().unwrap();
        assert!(bad.is_empty(), "{bad:?}");
        for draft in new {
            assert_eq!(state(&draft.document()), Some(1));
            assert_eq!(draft.kept().len(), 1);
        }
        let left = std::fs::read_dir(folder.path().join("b")).unwrap();
        for entry in left {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(!name.starts_with('.'), "{name}");
        }
    }
}

#[test]
#[ignore = "started by nothing_is_lost_when_the_program_is_killed"]
fn killed_child() {
    let folder = std::env::var_os(FOLDER).expect("the folder");
    let folder = Path::new(&folder);
    let drafts = Drafts::new(folder.join("a"));
    let mut draft = match drafts.list().unwrap().drafts.pop() {
        Some(draft) => draft,
        None => drafts.create(subject(), &odt(0)).unwrap(),
    };
    let mut n = draft
        .kept()
        .iter()
        .filter_map(|k| state(&k.path))
        .max()
        .unwrap();
    for i in 0..u32::MAX {
        n += 1;
        let bytes = odt(n);
        if i % 2 == 0 {
            save(&draft, &bytes);
        } else {
            // In place and in pieces.
            let mut file = std::fs::File::create(draft.document()).unwrap();
            for part in bytes.chunks(500) {
                file.write_all(part).unwrap();
                draft.look_last().unwrap();
            }
        }
        draft.look_last().unwrap();
        println!("kept {n}.");
        std::io::stdout().flush().unwrap();
        if i % 3 == 0 {
            Drafts::new(folder.join("b"))
                .create(subject(), &odt(1))
                .unwrap();
        }
    }
}

#[test]
fn finished_versions_are_known_after_any_stop() {
    let folder = tempfile::tempdir().unwrap();
    let (mut draft, mut clock) = start(folder.path());
    clock.look(&mut draft, 0);
    assert!(draft.is_open() && draft.finished().is_empty());
    let again = |draft: &Draft| Draft::open(draft.folder()).unwrap();

    // Stopped before the library has it: the object is there and waits.
    let path = draft.finish(1, "1.2.3", b"object").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"object");
    let mut draft = again(&draft);
    let one = |waits: Option<PathBuf>| Finished {
        copy: 1,
        uid: "1.2.3".into(),
        waits,
    };
    assert_eq!(draft.finished(), [one(Some(path.clone()))]);
    assert!(!draft.is_open());
    // The library has it, and may have moved the file. Twice does no harm.
    draft.taken("1.2.3").unwrap();
    draft.taken("1.2.3").unwrap();
    assert!(!path.exists());
    assert_eq!(draft.finished(), [one(None)]);
    let mut draft = again(&draft);
    assert_eq!(draft.finished(), [one(None)]);
    // Stopped between the note and the end of the file.
    std::fs::write(&path, b"object").unwrap();
    assert_eq!(again(&draft).finished(), [one(None)]);

    // The next state is a draft again.
    save(&draft, &odt(5));
    draft.look_last().unwrap();
    assert!(draft.is_open());
    draft.finish(2, "1.2.4", b"object").unwrap();
    draft.taken("1.2.4").unwrap();
    assert!(!draft.is_open());
    assert_eq!(draft.finished().len(), 2);
    for (copy, uid) in [(9, "1.2.5"), (2, "../x"), (2, ""), (2, "1.2.4")] {
        assert!(draft.finish(copy, uid, b"object").is_err(), "{uid}");
    }

    let drafts = Drafts::new(folder.path());
    let next = drafts.create_after(subject(), &odt(0), vec!["1.2.4".into()], None);
    assert_eq!(again(&next.unwrap()).replaces(), ["1.2.4"]);
}

#[test]
fn changed_rois_are_counted() {
    let mark = |image: &str, state: &str| RoiMark {
        image: image.into(),
        state: state.into(),
    };
    let then = [
        mark("1", "a"),
        mark("1", "a"),
        mark("1", "b"),
        mark("2", "c"),
    ];
    let all = Rois::new(None, then.to_vec());
    let some = Rois::new(Some(vec!["1".into()]), then.to_vec());
    let changed = |now: &[RoiMark]| [all.changed(now), some.changed(now)];
    let mut now = then.to_vec();
    now.reverse();
    assert_eq!(changed(&now), [0, 0]);
    // Another, a changed and a deleted one, and one that is on another image than before.
    now.push(mark("2", "d"));
    assert_eq!(changed(&now), [1, 0]);
    assert_eq!(changed(&then[1..]), [1, 1]);
    assert_eq!(changed(&[]), [4, 3]);
    now = then.to_vec();
    now[2] = mark("1", "x");
    assert_eq!(changed(&now), [1, 1]);
    now[2] = mark("2", "b");
    assert_eq!(changed(&now), [1, 1]);

    let folder = tempfile::tempdir().unwrap();
    let drafts = Drafts::new(folder.path());
    let draft = drafts.create_after(subject(), &odt(0), Vec::new(), Some(some.clone()));
    assert_eq!(draft.unwrap().rois(), Some(&some));
    assert_eq!(drafts.list().unwrap().drafts[0].rois(), Some(&some));
    let plain = drafts.create(subject(), &odt(0)).unwrap();
    assert_eq!(plain.rois(), None);
}
