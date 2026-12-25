//! Files that get their pixels in another encoding.

use std::fs::File;
use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use viewer_media::{Recode, Unsuitable};

use super::crash::Steps;
use super::*;

const J2K: &str = "1.2.840.10008.1.2.4.90";
const PLAIN: &str = "1.2.840.10008.1.2.1";

struct With(Recode);

impl Recoder<Unsuitable> for With {
    fn space(&self, from: &Path) -> io::Result<Result<u64, Unsuitable>> {
        self.0.space(from)
    }
    fn write(&self, from: &Path, to: &mut File) -> io::Result<Result<(), Unsuitable>> {
        self.0.write(from, to)
    }
}

fn recode(library: &Library, how: &dyn Recoder<Unsuitable>) -> RecodeReport<Unsuitable> {
    let images: Vec<ImageId> = all(library).iter().map(|f| f.image).collect();
    let go = AtomicBool::new(false);
    library.recode(&images, 0, how, &go, &|_| {}).unwrap()
}

fn all(library: &Library) -> Vec<StoredFile> {
    let studies = library.studies(&StudyQuery::default()).unwrap().rows;
    let files = studies
        .iter()
        .flat_map(|s| library.study_files(s.id).unwrap());
    files.collect()
}

/// Something that gets smaller, with values that need all bits.
fn image(study: u32, image: u32) -> Dicom {
    let mut d = Dicom::new(study, 1, image).size(64, 64);
    for at in 0..64 {
        d = d.pixel(
            at * 65 % 4096,
            (at as u16).wrapping_mul(1021) ^ image as u16,
        );
    }
    d
}

fn values(library: &Library) -> Vec<Vec<u8>> {
    let mut files = all(library);
    files.sort_by_key(|f| f.image);
    let read = |f: &StoredFile| {
        let file = viewer_dicom_core::DicomFile::open(&f.path).unwrap();
        file.decode_stored(0).unwrap().data
    };
    files.iter().map(read).collect()
}

#[test]
fn smaller_and_back_with_everything_as_it_was() {
    let t = Setup::new();
    let private =
        image(1, 1)
            .set(0x0009, 0x0010, "LO", "MAKER")
            .raw(0x0009, 0x1001, "UN", &[1, 2, 3, 4]);
    t.add("1.dcm", &private);
    t.add("2.dcm", &image(1, 2));
    let bytes = image(1, 3).encoded("1.2.840.10008.1.2", &[]);
    std::fs::write(t.source().join("3.dcm"), bytes).unwrap();
    t.import();
    let study = t.only_study();
    let entry = t.library.series(study.id).unwrap()[0]
        .representative
        .clone()
        .unwrap();
    t.library.set_key_image(entry.image, 0, true).unwrap();
    t.library.set_study_comment(study.id, "kept").unwrap();
    let (before, ids) = (values(&t.library), all(&t.library));

    let report = recode(&t.library, &With(Recode::Compress));
    assert_eq!(
        (report.done, report.left, report.stopped),
        (3, vec![], None)
    );
    assert!(report.after < report.before / 2, "{}", report.after);
    let files = all(&t.library);
    assert!(files.iter().all(|f| f.transfer_syntax_uid == J2K));
    assert_eq!(values(&t.library), before);
    let same = |a: &StoredFile, b: &StoredFile| (a.image, a.series) == (b.image, b.series);
    assert!(files.iter().zip(&ids).all(|(a, b)| same(a, b)));
    assert_eq!(t.library.key_images(study.id).unwrap().len(), 1);
    assert_eq!(t.only_study().comment, "kept");
    assert_consistent(&t.library);

    // The same files again are nothing new.
    let again = t.import();
    assert_eq!(
        (again.imported, again.duplicates, again.conflicts),
        (0, 3, 0)
    );

    let again = recode(&t.library, &With(Recode::Compress));
    let already =
        |l: &(ImageId, LeftAlone<Unsuitable>)| l.1 == LeftAlone::Refused(Unsuitable::Already);
    assert!(again.done == 0 && again.left.len() == 3 && again.left.iter().all(already));

    let report = recode(&t.library, &With(Recode::Decompress));
    assert_eq!((report.done, report.left.len()), (3, 0));
    let plain = all(&t.library);
    assert!(plain.iter().all(|f| f.transfer_syntax_uid == PLAIN));
    assert_eq!(values(&t.library), before);
    assert_consistent(&t.library);
    // Every element of the first one is what it was, byte by byte.
    let first = plain.iter().find(|f| f.image == ids[0].image).unwrap();
    let (was, now) = (private.bytes(), std::fs::read(&first.path).unwrap());
    let set = |bytes: &[u8]| {
        let at = bytes.windows(4).position(|w| w == [8, 0, 0x16, 0]).unwrap();
        bytes[at..].to_vec()
    };
    assert_eq!(set(&was), set(&now));

    // And it is found again without the database.
    drop(plain);
    let root = t.library.root().to_owned();
    drop(t.library);
    std::fs::remove_file(root.join("library.sqlite")).unwrap();
    super::lost::rebuild(&root);
    let library = Library::open(&root).unwrap();
    assert_eq!(all(&library).len(), 3);
}

#[test]
fn what_is_left_alone() {
    let t = Setup::new();
    t.add("good.dcm", &image(1, 1));
    // Compressed with loss: rubbish, but nobody may even try.
    let lossy = image(2, 1).encoded("1.2.840.10008.1.2.4.50", &[]);
    std::fs::write(t.source().join("lossy.dcm"), &lossy).unwrap();
    let signed = image(3, 1).raw(0xFFFA, 0xFFFA, "SQ", &[]);
    t.add("signed.dcm", &signed);
    t.add("locked.dcm", &image(4, 1));
    // Noise does not get smaller.
    t.add("small.dcm", &Dicom::new(5, 1, 1));
    t.import();
    let linked = t.dir.path().join("linked");
    image(6, 1).write(&linked.join("linked.dcm"));
    import(&t.library, linked.clone(), ImportMode::Index);
    let studies = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let named = |n: u32| {
        studies
            .iter()
            .find(|s| s.patient_id == format!("ID{n}"))
            .unwrap()
            .id
    };
    t.library.set_locked(named(4), true).unwrap();
    // Changed on the disk since the import.
    t.library.study_files(named(1)).unwrap();
    let mut before = std::collections::BTreeMap::new();
    for file in all(&t.library) {
        before.insert(file.image, std::fs::read(&file.path).unwrap());
    }
    let report = recode(&t.library, &With(Recode::Compress));
    assert_eq!(report.done, 1);
    let why = |study: StudyId| {
        let image = t.library.study_files(study).unwrap()[0].image;
        report.left.iter().find(|l| l.0 == image).unwrap().1
    };
    assert_eq!(why(named(2)), LeftAlone::Refused(Unsuitable::Lossy));
    assert_eq!(why(named(3)), LeftAlone::Refused(Unsuitable::Signed));
    assert_eq!(why(named(4)), LeftAlone::Locked);
    assert_eq!(why(named(5)), LeftAlone::Refused(Unsuitable::NotSmaller));
    assert_eq!(why(named(6)), LeftAlone::Linked);
    for file in all(&t.library) {
        let same = std::fs::read(&file.path).unwrap() == before[&file.image];
        assert_eq!(same, file.study != named(1));
    }
    assert_consistent(&t.library);

    // One that is no longer what was imported is not taken for the truth.
    let study = named(1);
    let path = t.library.study_files(study).unwrap()[0].path.clone();
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 20;
    bytes[last] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    let image = t.library.study_files(study).unwrap()[0].image;
    let go = AtomicBool::new(false);
    let how = With(Recode::Decompress);
    let report = t.library.recode(&[image], 0, &how, &go, &|_| {}).unwrap();
    assert_eq!(report.left, [(image, LeftAlone::Damaged)]);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

/// Writes a file in which one thing is not as it was.
struct Wrong(fn(Vec<u8>) -> Vec<u8>);

impl Recoder<Unsuitable> for Wrong {
    fn space(&self, _: &Path) -> io::Result<Result<u64, Unsuitable>> {
        Ok(Ok(0))
    }
    fn write(&self, from: &Path, to: &mut File) -> io::Result<Result<(), Unsuitable>> {
        use std::io::Write;
        to.write_all(&(self.0)(std::fs::read(from)?))?;
        Ok(Ok(()))
    }
}

#[test]
fn a_file_that_is_not_the_same_never_takes_the_place() {
    let t = Setup::new();
    t.add("1.dcm", &image(1, 1));
    t.import();
    let path = all(&t.library)[0].path.clone();
    let before = std::fs::read(&path).unwrap();
    let wrong: [fn(Vec<u8>) -> Vec<u8>; 4] = [
        // A pixel, a name, the end, all of it.
        |mut b| {
            let at = b.len() - 100;
            b[at] ^= 1;
            b
        },
        |mut b| {
            let at = b.windows(7).position(|w| w == b"Patient").unwrap();
            b[at] = b'p';
            b
        },
        |mut b| {
            b.truncate(b.len() - 2);
            b
        },
        |_| Vec::new(),
    ];
    for make in wrong {
        let report = recode(&t.library, &Wrong(make));
        assert_eq!(report.done, 0);
        assert_eq!(report.left[0].1, LeftAlone::NotTheSame);
        assert_eq!(all(&t.library)[0].path, path);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_consistent(&t.library);
    }
    // Somebody deletes the study meanwhile.
    struct Gone<'a>(&'a Library, StudyId);
    impl Recoder<Unsuitable> for Gone<'_> {
        fn space(&self, _: &Path) -> io::Result<Result<u64, Unsuitable>> {
            Ok(Ok(0))
        }
        fn write(&self, from: &Path, to: &mut File) -> io::Result<Result<(), Unsuitable>> {
            let done = Recode::Compress.write(from, to);
            self.0.set_locked(self.1, true).unwrap();
            done
        }
    }
    let study = t.only_study().id;
    let report = recode(&t.library, &Gone(&t.library, study));
    assert_eq!(report.left[0].1, LeftAlone::Changed);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_consistent(&t.library);
}

/// Compressing goes on while somebody exports: the places that he knows stay.
#[test]
fn files_stay_where_somebody_reads_them() {
    let t = Setup::new();
    for n in 1..=3 {
        t.add(&format!("{n}.dcm"), &image(1, n));
    }
    t.import();
    let first = t.library.hold_files();
    let second = t.library.hold_files();
    let known = all(&t.library);
    let bytes: Vec<_> = known
        .iter()
        .map(|f| std::fs::read(&f.path).unwrap())
        .collect();
    assert_eq!(recode(&t.library, &With(Recode::Compress)).done, 3);
    let there = || known.iter().filter(|f| f.path.exists()).count();
    // The places are new for everybody who asks now, and a second change keeps those too.
    let now = all(&t.library);
    assert!(now.iter().zip(&known).all(|(a, b)| a.path != b.path));
    assert_eq!(recode(&t.library, &With(Recode::Decompress)).done, 3);
    drop(first);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(there(), 3);
    for (file, bytes) in known.iter().zip(&bytes) {
        assert!(std::fs::read(&file.path).unwrap() == *bytes);
    }
    drop(second);
    let started = std::time::Instant::now();
    while there() > 0 || now.iter().any(|f| f.path.exists()) {
        assert!(
            started.elapsed().as_secs() < 20,
            "the old files stay for ever"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_consistent(&t.library);

    // Deleted ones do not wait for anybody.
    let _held = t.library.hold_files();
    let known = all(&t.library);
    let study = t.only_study().id;
    t.library.delete_studies(&[study]).unwrap();
    assert!(known.iter().all(|f| !f.path.exists()));
}

#[test]
fn cancelled_or_without_room() {
    let t = Setup::new();
    for n in 1..=8 {
        t.add(&format!("{n}.dcm"), &image(1, n));
    }
    t.import();
    let before = values(&t.library);
    let images: Vec<ImageId> = all(&t.library).iter().map(|f| f.image).collect();
    let stop = AtomicBool::new(false);
    let how = With(Recode::Compress);
    let after_two = |n| {
        if n >= 2 {
            stop.store(true, Ordering::Relaxed);
        }
    };
    let report = t
        .library
        .recode(&images, 0, &how, &stop, &after_two)
        .unwrap();
    assert_eq!(report.stopped, Some(RecodeStopped::Cancelled));
    assert!((2..8).contains(&report.done));
    assert_eq!(values(&t.library), before);
    assert_consistent(&t.library);
    let go = AtomicBool::new(false);
    let report = t
        .library
        .recode(&images, u64::MAX, &how, &go, &|_| {})
        .unwrap();
    assert_eq!(
        (report.done, report.stopped),
        (0, Some(RecodeStopped::DiskFull))
    );
    assert_consistent(&t.library);
}

/// Runs in a process of its own and is killed at the step given.
#[test]
#[ignore = "started by killed_while_compressing"]
fn child() {
    let Ok(root) = std::env::var("VIEWER_RECODE_ROOT") else {
        return;
    };
    let at: u32 = std::env::var("VIEWER_RECODE_STEP")
        .unwrap()
        .parse()
        .unwrap();
    let fs = Steps(AtomicU32::new(0), move |n| {
        if n == at {
            std::process::abort();
        }
    });
    let library = Library::open_with(Path::new(&root), Box::new(fs)).unwrap();
    // Half a file, as when it is killed while it is written.
    struct Killed(bool);
    impl Recoder<Unsuitable> for Killed {
        fn space(&self, from: &Path) -> io::Result<Result<u64, Unsuitable>> {
            Recode::Compress.space(from)
        }
        fn write(&self, from: &Path, to: &mut File) -> io::Result<Result<(), Unsuitable>> {
            let done = Recode::Compress.write(from, to);
            if self.0 {
                to.set_len(to.metadata()?.len() / 2)?;
                std::process::abort();
            }
            done
        }
    }
    recode(&library, &Killed(at == 0));
    std::fs::write(Path::new(&root).join("compressed"), "").unwrap();
}

#[test]
fn killed_while_compressing() {
    let t = Setup::new();
    t.add("1.dcm", &image(1, 1));
    t.add("2.dcm", &image(1, 2));
    t.import();
    let before = values(&t.library);
    let root = t.library.root().to_owned();
    let mut seen = std::collections::BTreeSet::new();
    for step in 0.. {
        let copy = t.dir.path().join(format!("killed-{step}"));
        super::lost::copy_open(&t.library, &copy);
        for file in files_in(&root.join("files")) {
            let to = copy.join(file.strip_prefix(&root).unwrap());
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(&file, to).unwrap();
        }
        let ended = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::recoded::child", "--ignored"])
            .env("VIEWER_RECODE_ROOT", &copy)
            .env("VIEWER_RECODE_STEP", step.to_string())
            .output()
            .unwrap();
        let library = Library::open(&copy).unwrap();
        assert_consistent(&library);
        assert_eq!(values(&library), before, "step {step}");
        let done = all(&library);
        seen.insert(done.iter().filter(|f| f.transfer_syntax_uid == J2K).count());
        std::fs::remove_dir_all(&copy).ok();
        if ended.status.success() && step > 0 {
            break;
        }
    }
    // Two threads replace them, so there is not always a step with only one.
    assert!(seen.contains(&0) && seen.contains(&2), "{seen:?}");
}
