//! Files with a known SOP Instance UID: the same data, or not.

use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use super::crash::Steps;
use super::*;
use crate::fs::{FileSystem, RealFs};

const EXPLICIT: &str = "1.2.840.10008.1.2.1";
const IMPLICIT: &str = "1.2.840.10008.1.2";
const BIG_ENDIAN: &str = "1.2.840.10008.1.2.2";
const DEFLATED: &str = "1.2.840.10008.1.2.1.99";
const RLE: &str = "1.2.840.10008.1.2.5";
const JPEG: &str = "1.2.840.10008.1.2.4.50";

/// With an attribute of every sort that is compared in a way of its own.
fn base() -> Dicom {
    Dicom::new(1, 1, 1)
        .set(0x0009, 0x0010, "LO", "MAKER")
        .set(0x0009, 0x1001, "LO", "private")
        .raw(0x0009, 0x1002, "OB", &[1, 2, 3, 4])
}

fn receive(library: &Library, name: &str, bytes: &[u8]) -> Received {
    let path = library.incoming_dir().join(name);
    std::fs::write(&path, bytes).unwrap();
    let got = library.import_received(&path).unwrap();
    assert!(!path.exists());
    got
}

fn conflict_of(got: Received) -> ConflictId {
    match got {
        Received::Conflict { conflict, .. } => conflict,
        other => panic!("{other:?}"),
    }
}

/// Everything the library holds, by the file's bytes.
fn contents(library: &Library) -> Vec<Vec<u8>> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for study in library.studies(&StudyQuery::default()).unwrap().rows {
        let files = library.study_files(study.id).unwrap();
        paths.extend(files.into_iter().map(|f| f.path));
    }
    paths.extend(library.conflicts().unwrap().into_iter().map(|c| c.path));
    paths.iter().map(|p| std::fs::read(p).unwrap()).collect()
}

#[test]
fn the_same_data_is_a_duplicate() {
    let implementation = b"\x02\x00\x13\x00SH\x04\x00OTHR";
    let unknown = |d: Dicom| d.raw(0x0008, 0x0060, "UN", b"CT");
    // 0008,1140 Referenced Image Sequence with one item, in both lengths.
    let item = b"\x08\x00\x50\x11UI\x04\x001.2\0";
    let implicit_item = b"\x08\x00\x50\x11\x04\x00\x00\x001.2\0";
    let fixed = |item: &[u8]| {
        let mut out = b"\xFE\xFF\x00\xE0".to_vec();
        out.extend((item.len() as u32).to_le_bytes());
        out.extend(item);
        out
    };
    let with_items = base().raw(0x0008, 0x1140, "SQ", &fixed(item));
    let mut open = base().raw(0x0008, 0x1140, "SQ", b"").bytes();
    let at = open.windows(4).position(|w| w == b"\x40\x11SQ").unwrap() + 6;
    open.splice(
        at..at + 4,
        [
            &b"\xFF\xFF\xFF\xFF\xFE\xFF\x00\xE0\xFF\xFF\xFF\xFF"[..],
            item,
            b"\xFE\xFF\x0D\xE0\0\0\0\0\xFE\xFF\xDD\xE0\0\0\0\0",
        ]
        .concat(),
    );
    let padded = base().raw(0xFFFC, 0xFFFC, "OB", &[0; 6]).bytes();
    let mut zeros = base().bytes();
    zeros.extend([0; 300]);
    let sender = base()
        .set(0x0008, 0x0054, "AE", "PACS")
        .set(0x0008, 0x0056, "CS", "ONLINE");
    for (what, first, second) in [
        ("bytes", base().bytes(), base().bytes()),
        (
            "File Meta",
            base().bytes(),
            base().encoded(EXPLICIT, implementation),
        ),
        ("implicit", base().bytes(), base().encoded(IMPLICIT, &[])),
        (
            "big endian",
            base().bytes(),
            base().encoded(BIG_ENDIAN, &[]),
        ),
        ("deflated", base().bytes(), base().encoded(DEFLATED, &[])),
        ("RLE", base().bytes(), base().encoded(RLE, &[])),
        ("not RLE", base().encoded(RLE, &[]), base().bytes()),
        ("lossy", base().encoded(JPEG, &[]), {
            base().set(0x0008, 0x0054, "AE", "PACS").encoded(JPEG, &[])
        }),
        ("UN", base().bytes(), unknown(base()).bytes()),
        ("sender", base().bytes(), sender.bytes()),
        (
            "group length",
            base().bytes(),
            base().raw(0x0008, 0x0000, "UL", &[9, 0, 0, 0]).bytes(),
        ),
        ("padding", base().bytes(), padded),
        ("zeros", base().bytes(), zeros),
        ("open sequence", with_items.bytes(), open),
        (
            "sequence as UN",
            with_items.bytes(),
            base()
                .raw(0x0008, 0x1140, "UN", &fixed(implicit_item))
                .bytes(),
        ),
    ] {
        let t = Setup::new();
        assert!(matches!(
            receive(&t.library, "1", &first),
            Received::Imported { .. }
        ));
        let got = receive(&t.library, "2", &second);
        assert!(matches!(got, Received::Duplicate { .. }), "{what}: {got:?}");
        assert_eq!(contents(&t.library), [first], "{what}");
        assert_consistent(&t.library);
    }
}

#[test]
fn different_data_is_kept_as_a_conflict() {
    // 0009,1003 as UN with undefined length: the parser leaves it out.
    let private_sequence = |value: &[u8; 4]| {
        let mut bytes = base().raw(0x0009, 0x1003, "UN", b"").bytes();
        let at = bytes.windows(4).position(|w| w == b"\x03\x10UN").unwrap() + 6;
        let inner = [
            &b"\xFF\xFF\xFF\xFF\xFE\xFF\x00\xE0\xFF\xFF\xFF\xFF\x09\x00\x10\x00\x04\0\0\0"[..],
            value,
            b"\xFE\xFF\x0D\xE0\0\0\0\0\xFE\xFF\xDD\xE0\0\0\0\0",
        ];
        bytes.splice(at..at + 4, inner.concat());
        bytes
    };
    let digital_signature = |v: &str| base().set(0xFFFA, 0x0001, "LO", v).bytes();
    let mut cut = base().pixel(3, 7).bytes();
    cut.truncate(cut.len() - 4);
    let item = b"\xFE\xFF\x00\xE0\x0C\0\0\0\x08\x00\x50\x11UI\x04\x001.2\0";
    let other_item = b"\xFE\xFF\x00\xE0\x0C\0\0\0\x08\x00\x50\x11UI\x04\x001.3\0";
    use ConflictKind::*;
    for (what, first, second, kind, tag) in [
        (
            "pixel",
            base().bytes(),
            base().pixel(3, 7).bytes(),
            Pixels,
            None,
        ),
        (
            "pixel in RLE",
            base().bytes(),
            base().pixel(3, 7).encoded(RLE, &[]),
            Pixels,
            None,
        ),
        (
            "lossy",
            base().bytes(),
            base().encoded(JPEG, &[]),
            Pixels,
            None,
        ),
        (
            "name in another case",
            base().bytes(),
            base().set(0x0010, 0x0010, "PN", "TEST^Patient1").bytes(),
            Identity,
            Some((0x0010, 0x0010)),
        ),
        (
            "sex and pixel",
            base().bytes(),
            base().set(0x0010, 0x0040, "CS", "M").pixel(3, 7).bytes(),
            Identity,
            Some((0x0010, 0x0040)),
        ),
        (
            "private value",
            base().bytes(),
            base().set(0x0009, 0x1001, "LO", "changed").bytes(),
            Attributes,
            Some((0x0009, 0x1001)),
        ),
        (
            "private bytes, implicit",
            base().bytes(),
            base()
                .raw(0x0009, 0x1002, "OB", &[1, 2, 3, 5])
                .encoded(IMPLICIT, &[]),
            Attributes,
            Some((0x0009, 0x1002)),
        ),
        (
            "private sequence",
            private_sequence(b"AAAA"),
            private_sequence(b"AAAB"),
            Attributes,
            Some((0x0009, 0x0010)),
        ),
        (
            "after the pixels",
            digital_signature("A"),
            digital_signature("B"),
            Attributes,
            Some((0xFFFA, 0x0001)),
        ),
        (
            "in a sequence",
            base().raw(0x0008, 0x1140, "SQ", item).bytes(),
            base().raw(0x0008, 0x1140, "SQ", other_item).bytes(),
            Attributes,
            Some((0x0008, 0x1150)),
        ),
        (
            "missing",
            base().bytes(),
            base().without(0x0028, 0x0030).bytes(),
            Attributes,
            Some((0x0028, 0x0030)),
        ),
        ("cut off", base().bytes(), cut, Unknown, None),
    ] {
        let t = Setup::new();
        let Received::Imported { image, study } = receive(&t.library, "1", &first) else {
            panic!("{what}");
        };
        let got = receive(&t.library, "Name", &second);
        let conflict = conflict_of(got);
        assert_eq!(
            got,
            Received::Conflict {
                image,
                study,
                conflict
            }
        );
        assert_eq!(contents(&t.library), [first, second.clone()], "{what}");
        let list = t.library.conflicts().unwrap();
        let c = &list[0];
        assert_eq!((c.id, c.image, c.study), (conflict, image, study));
        assert_eq!((c.kind, c.size), (kind, second.len() as u64), "{what}");
        assert_eq!(c.original_name, "Name");
        assert_eq!((c.origin, c.indexed), (ConflictOrigin::Received, false));
        assert!(!format!("{list:?}").contains("Name"));
        assert_eq!(t.only_study().conflict_count, 1);
        assert_eq!(t.only_study().image_count, 1);
        if kind != Unknown {
            let found = t.library.differences(conflict).unwrap();
            assert_eq!(found.attributes.first().map(|a| a.tag), tag, "{what}");
        } else {
            assert!(matches!(
                t.library.differences(conflict),
                Err(Error::Damaged)
            ));
        }

        // The sender repeats itself.
        for name in ["a", "b"] {
            let again = receive(&t.library, name, &second);
            assert_eq!(again, Received::Duplicate { image, study }, "{what}");
        }
        assert_eq!(t.library.conflicts().unwrap(), list);
        assert_consistent(&t.library);
        t.library.discard(conflict).unwrap();
        assert!(t.library.conflicts().unwrap().is_empty());
        assert_consistent(&t.library);
    }
}

#[test]
fn another_patient_is_another_study() {
    let t = Setup::new();
    receive(&t.library, "1", &base().bytes());
    let other = base().set(0x0010, 0x0010, "PN", "Somebody^Else").bytes();
    let got = receive(&t.library, "2", &other);
    assert!(matches!(got, Received::Imported { .. }));
    assert_eq!(contents(&t.library).len(), 2);
}

#[test]
fn differences_have_names_and_values_but_no_debug_text() {
    let t = Setup::new();
    let item = b"\xFE\xFF\x00\xE0\x0C\0\0\0\x08\x00\x50\x11UI\x04\x001.2\0";
    let other_item = b"\xFE\xFF\x00\xE0\x0C\0\0\0\x08\x00\x50\x11UI\x04\x001.3\0";
    let first = base()
        .set(0x0008, 0x0005, "CS", "ISO_IR 100")
        .raw(0x0008, 0x1030, "LO", b"Sch\xE4del ")
        .raw(0x0008, 0x1140, "SQ", item);
    let second = first
        .clone()
        .raw(0x0008, 0x1030, "LO", b"Fu\xDF ")
        .raw(0x0008, 0x1140, "SQ", other_item)
        .raw(0x0009, 0x1002, "OB", &[1, 2, 3, 5])
        .set(0x0010, 0x0040, "CS", "F");
    receive(&t.library, "1", &first.bytes());
    let id = conflict_of(receive(&t.library, "2", &second.bytes()));
    let found = t.library.differences(id).unwrap();
    assert_eq!(found.same_pixels, Some(true));
    let rows: Vec<_> = found
        .attributes
        .iter()
        .map(|a| (a.name.as_str(), a.kept.as_deref(), a.new.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            ("StudyDescription", Some("Schädel"), Some("Fuß")),
            (
                "ReferencedImageSequence[1] > ReferencedSOPClassUID",
                Some("1.2"),
                Some("1.3")
            ),
            (
                "(0009,1002)",
                Some("4 bytes: 01 02 03 04"),
                Some("4 bytes: 01 02 03 05")
            ),
            ("PatientSex", None, Some("F")),
        ]
    );
    let text = format!("{found:?}");
    assert!(!text.contains("Fu") && text.contains("0010,0040"), "{text}");
}

fn damage(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let last = bytes.len() - 3;
    bytes[last] ^= 0x55;
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_damaged_file_does_not_cost_the_good_one() {
    let t = Setup::new();
    let (good, other) = (base().bytes(), base().pixel(0, 9).bytes());
    let Received::Imported { image, .. } = receive(&t.library, "1", &good) else {
        panic!();
    };
    let path = || t.library.image_file(image).unwrap().path;
    // The hash says that the new one is what the stored one was.
    damage(&path());
    let got = receive(&t.library, "2", &good);
    assert!(matches!(got, Received::Imported { image: i, .. } if i == image));
    assert!(contents(&t.library) == std::slice::from_ref(&good));
    // Not this one, so it is a conflict.
    damage(&path());
    conflict_of(receive(&t.library, "3", &other));
    assert_eq!(contents(&t.library)[1], other);
    // The same with a damaged conflict: there is still only one.
    damage(&t.library.conflicts().unwrap()[0].path);
    conflict_of(receive(&t.library, "4", &other));
    assert_eq!(t.library.conflicts().unwrap().len(), 1);
    assert_eq!(contents(&t.library)[1], other);
    // The stored one is gone. A different file does not take its place.
    let third = base().pixel(0, 10).bytes();
    std::fs::remove_file(path()).unwrap();
    conflict_of(receive(&t.library, "5", &third));
    assert_eq!(t.library.conflicts().unwrap().len(), 2);
    receive(&t.library, "6", &good);
    assert_eq!(contents(&t.library), [good, other, third]);
    assert_consistent(&t.library);
}

#[test]
fn files_indexed_in_place() {
    let t = Setup::new();
    let one = t.add("one", &base());
    let two = t.add("two", &base().pixel(1, 5));
    let index = |path: &PathBuf| import(&t.library, path.clone(), ImportMode::Index);
    assert_eq!(index(&one).imported, 1);
    assert_eq!(index(&one).duplicates, 1);
    let done = index(&two);
    assert_eq!((done.conflicts, done.done()), (1, 1));
    let conflict = t.library.conflicts().unwrap().remove(0);
    assert!(conflict.indexed);
    assert_eq!(conflict.path, two.canonicalize().unwrap());
    assert!(files_in(&t.library.root().join("conflicts")).is_empty());
    assert_eq!(index(&two).duplicates, 1);

    // The conflicting file changes: still one row.
    base().pixel(1, 6).write(&two);
    assert_eq!(index(&two).conflicts, 1);
    assert_eq!(t.library.conflicts().unwrap().len(), 1);

    // The indexed file changes: the row and the picture follow.
    let study = t.only_study().id;
    let entry = |n: usize| t.library.series(study).unwrap()[n].representative.clone();
    let image = entry(0).unwrap().image;
    let before = t.library.thumbnail(image, 0).unwrap();
    base().size(6, 6).set(0x0020, 0x0013, "IS", "7").write(&one);
    let done = index(&one);
    assert_eq!((done.restored, done.conflicts), (1, 0));
    let now = entry(0).unwrap();
    assert_eq!((now.image, now.instance_number), (image, Some(7)));
    let after = t.library.thumbnail(image, 0).unwrap();
    assert_ne!((before.width, &before.rgba), (after.width, &after.rgba));

    // The two change places without being copied.
    let replaced = t
        .library
        .use_new(t.library.conflicts().unwrap()[0].id)
        .unwrap();
    assert_eq!(replaced.image, image);
    let row = t.library.image_file(image).unwrap();
    assert_eq!(row.path, two.canonicalize().unwrap());
    let old = t.library.conflicts().unwrap().remove(0);
    assert_eq!(old.path, one.canonicalize().unwrap());
    assert_eq!(old.origin, ConflictOrigin::Replaced);
    assert_eq!(index(&one).duplicates + index(&two).duplicates, 2);
    let report = t.library.delete_studies(&[study]).unwrap();
    assert_eq!((report.files_left, report.files_removed), (2, 0));
    assert!(one.exists() && two.exists());
}

#[test]
fn use_new_changes_places_and_back() {
    let t = Setup::new();
    let old = Dicom::new(1, 1, 1);
    let new = Dicom::new(1, 1, 1)
        .set(0x0020, 0x000E, "UI", "1.1.9")
        .set(0x0020, 0x0011, "IS", "9")
        .frames(3);
    let Received::Imported { image, study } = receive(&t.library, "1", &old.bytes()) else {
        panic!();
    };
    receive(&t.library, "other", &Dicom::new(1, 2, 1).bytes());
    let id = conflict_of(receive(&t.library, "2", &new.bytes()));
    let third = old.clone().pixel(0, 77);
    let other = conflict_of(receive(&t.library, "3", &third.bytes()));
    let series = t.library.series(study).unwrap()[0].id;
    t.library.set_series_comment(series, "look here").unwrap();
    t.library.set_key_image(image, 0, true).unwrap();
    t.library.set_study_comment(study, "comment").unwrap();
    let album = t.library.create_album("Teaching").unwrap();
    t.library.add_to_album(album, &[study]).unwrap();
    t.library.thumbnail(image, 0).unwrap();

    let done = t.library.use_new(id).unwrap();
    assert_eq!((done.image, done.study), (image, study));
    assert!(done.series_changed && done.frame_count_changed);
    assert_eq!(done.key_images_dropped, 0);
    let file = t.library.image_file(image).unwrap();
    assert_eq!(std::fs::read(file.path).unwrap(), new.bytes());
    let conflicts = t.library.conflicts().unwrap();
    assert_eq!(conflicts.len(), 2);
    assert!(conflicts.iter().all(|c| c.id != id && c.image == image));
    let kept = conflicts.iter().find(|c| c.id != other).unwrap();
    assert_eq!(Some(kept.id), done.conflict);
    assert_eq!(std::fs::read(&kept.path).unwrap(), old.bytes());
    assert_eq!(kept.origin, ConflictOrigin::Replaced);
    let list = t.library.series(study).unwrap();
    assert_eq!(list.len(), 2);
    let moved = &list[1];
    assert_eq!(
        (
            moved.series_number,
            moved.frame_count,
            moved.key_image_count
        ),
        (Some(9), 3, 1)
    );
    assert_eq!(moved.comment, "look here");
    let row = t.library.study(study).unwrap().unwrap();
    assert_eq!((row.comment.as_str(), row.conflict_count), ("comment", 2));
    assert_eq!(t.library.albums().unwrap()[0].study_count, 1);
    assert_consistent(&t.library);
    // Whoever sends the old one again adds nothing.
    let again = receive(&t.library, "4", &old.bytes());
    assert_eq!(again, Received::Duplicate { image, study });

    t.library.set_key_image(image, 2, true).unwrap();
    let back = t.library.use_new(kept.id).unwrap();
    assert_eq!(back.key_images_dropped, 1);
    let file = t.library.image_file(image).unwrap();
    assert_eq!(std::fs::read(file.path).unwrap(), old.bytes());
    assert_eq!(t.library.key_images(study).unwrap().len(), 1);
    assert!(matches!(t.library.use_new(id), Err(Error::NotFound(_))));
    assert_consistent(&t.library);

    // A damaged conflict is not used, a missing image is no obstacle.
    let path = |id| {
        let list = t.library.conflicts().unwrap();
        list.into_iter().find(|c| c.id == id).unwrap().path
    };
    damage(&path(other));
    assert!(matches!(t.library.use_new(other), Err(Error::Damaged)));
    assert_eq!(t.library.conflicts().unwrap().len(), 2);
    let file = t.library.image_file(image).unwrap();
    std::fs::remove_file(file.path).unwrap();
    let done = t.library.use_new(back.conflict.unwrap()).unwrap();
    assert_eq!(done.conflict, None);
    assert_consistent(&t.library);
}

#[test]
fn conflicts_go_with_their_study_but_not_by_autoclean() {
    let t = Setup::new();
    for i in 1..=2 {
        receive(&t.library, "1", &Dicom::new(i, 1, 1).bytes());
    }
    receive(&t.library, "2", &Dicom::new(1, 1, 1).pixel(0, 9).bytes());
    let db = rusqlite::Connection::open(t.library.root().join("library.sqlite")).unwrap();
    db.execute("UPDATE study SET date_added = 1000", [])
        .unwrap();
    let study = t.library.conflicts().unwrap()[0].study;
    let policy = AutocleanPolicy {
        study_older_than_days: Some(1),
        ..Default::default()
    };
    let list = t.library.propose_autoclean(&policy).unwrap();
    assert!(list.len() == 1 && list[0].study != study);
    let report = t.library.apply_autoclean(&[study]).unwrap();
    assert_eq!(report.skipped, [study]);
    let report = t.library.delete_studies(&[study]).unwrap();
    assert_eq!((report.images, report.files_removed), (1, 2));
    assert!(t.library.conflicts().unwrap().is_empty());
    assert_consistent(&t.library);
}

#[test]
fn conflicting_files_at_the_same_time() {
    // In one batch, and from several threads.
    for round in 0..5 {
        let t = Setup::new();
        for i in 0..20 {
            t.add(&format!("{i}"), &base().pixel(0, 100 + i % 5));
        }
        let library = &t.library;
        std::thread::scope(|scope| {
            for worker in 0..3 {
                scope.spawn(move || {
                    for i in 0..5 {
                        let name = format!("{worker}-{i}");
                        receive(library, &name, &base().pixel(0, 100 + i).bytes());
                    }
                });
            }
            let done = scope.spawn(|| t.import()).join().unwrap();
            assert_eq!((done.done(), done.failed), (20, 0), "round {round}");
        });
        let mut found = contents(library);
        found.sort();
        let mut wanted: Vec<_> = (0..5).map(|i| base().pixel(0, 100 + i).bytes()).collect();
        wanted.sort();
        assert!(found == wanted, "round {round}: {} files", found.len());
        // What lost a race is swept away.
        t.import();
        assert_consistent(library);
    }
}

#[test]
fn events_name_new_images_and_conflicts() {
    let t = Setup::new();
    for i in 1..=250 {
        t.add(&format!("a{i:03}"), &Dicom::new(1, 1, i));
    }
    t.add("b", &Dicom::new(1, 1, 1).pixel(0, 9));
    t.add("c", &Dicom::new(1, 1, 2));
    let job = t.library.import(
        vec![t.source()],
        ImportOptions {
            min_free_bytes: 0,
            ..Default::default()
        },
    );
    let (mut new, mut conflicts) = (Vec::new(), Vec::new());
    for event in job.unwrap().events {
        match event {
            ImportEvent::Imported(images) => {
                assert!(!images.is_empty() && images.len() <= 100);
                new.extend(images);
            }
            ImportEvent::Conflict { conflict, .. } => conflicts.push(conflict),
            _ => {}
        }
    }
    new.sort();
    let study = t.only_study().id;
    let mut files: Vec<_> = t.library.study_files(study).unwrap();
    files.sort_by_key(|f| f.image);
    assert_eq!(files.len(), 250);
    assert!(files.iter().map(|f| (f.image, study)).eq(new));
    assert_eq!(conflicts, [t.library.conflicts().unwrap()[0].id]);
}

/// Fails every write from the one given on, as a full disk does.
struct FullFrom {
    done: std::sync::Arc<AtomicU32>,
    at: std::sync::Arc<AtomicU32>,
}

impl FullFrom {
    fn write<T>(&self, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        if self.done.fetch_add(1, Ordering::SeqCst) >= self.at.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        f()
    }
}

impl FileSystem for FullFrom {
    fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
        self.write(|| RealFs.begin_copy(from, to)).inspect_err(|_| {
            std::fs::write(to, "part").unwrap();
        })
    }
    fn settle(&self, files: &[PathBuf]) -> io::Result<()> {
        self.write(|| RealFs.settle(files))
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.write(|| RealFs.rename(from, to))
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        RealFs.remove(path)
    }
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        self.write(|| RealFs.create_dir(path))
    }
    fn sync_dir(&self, path: &Path) -> io::Result<()> {
        self.write(|| RealFs.sync_dir(path))
    }
    fn available_space(&self, _: &Path) -> io::Result<u64> {
        Ok(u64::MAX)
    }
}

#[test]
fn a_full_disk_at_every_write() {
    let (one, two) = (base().bytes(), base().pixel(0, 9).bytes());
    let mut at = 0;
    loop {
        let dir = tempfile::tempdir().unwrap();
        let (done, limit) = (
            std::sync::Arc::new(AtomicU32::new(0)),
            std::sync::Arc::new(AtomicU32::new(u32::MAX)),
        );
        let fs = Box::new(FullFrom {
            done: done.clone(),
            at: limit.clone(),
        });
        let library = Library::open_with(&dir.path().join("library"), fs).unwrap();
        let paths = [
            library.incoming_dir().join("1"),
            library.incoming_dir().join("2"),
        ];
        std::fs::write(&paths[0], &one).unwrap();
        std::fs::write(&paths[1], &two).unwrap();
        limit.store(done.load(Ordering::SeqCst) + at, Ordering::SeqCst);
        let mut full = false;
        for path in &paths {
            match library.import_received(path) {
                Ok(_) => assert!(!path.exists()),
                Err(Error::DiskFull) => {
                    full = true;
                    assert!(path.exists());
                }
                Err(e) => panic!("{e}"),
            }
        }
        if let Some(c) = library.conflicts().unwrap().first() {
            match library.use_new(c.id) {
                Ok(_) => {}
                Err(Error::DiskFull) => full = true,
                Err(e) => panic!("{e}"),
            }
        }
        let waiting = files_in(&library.incoming_dir());
        let mut held = contents(&library);
        held.extend(waiting.iter().map(|p| std::fs::read(p).unwrap()));
        assert!(held.contains(&one) && held.contains(&two), "write {at}");
        limit.store(u32::MAX, Ordering::SeqCst);
        for path in waiting {
            library.import_received(&path).unwrap();
        }
        assert_eq!(contents(&library).len(), 2);
        // The next import sweeps what was left behind.
        import(&library, dir.path().join("none"), ImportMode::Copy);
        assert_consistent(&library);
        if !full {
            break;
        }
        at += 1;
    }
    println!("full at {at} writes");
    assert!(at > 10);
}

fn three_versions() -> [Vec<u8>; 3] {
    [
        base().bytes(),
        base().pixel(0, 9).bytes(),
        base().pixel(0, 10).frames(2).bytes(),
    ]
}

/// Receive three files with one UID, change two of them over, and discard
/// the one that is no longer used.
fn work(root: &Path, fs: Box<dyn FileSystem>) {
    let library = Library::open_with(root, fs).unwrap();
    for path in files_in(&library.incoming_dir()) {
        library.import_received(&path).unwrap();
    }
    let image = library.conflicts().unwrap()[0].image;
    library.thumbnail(image, 0).unwrap();
    let first = library.conflicts().unwrap()[0].id;
    let replaced = library.use_new(first).unwrap();
    std::fs::write(root.join("discarding"), "").unwrap();
    library.discard(replaced.conflict.unwrap()).unwrap();
}

/// Runs in a process of its own and is killed at the step given.
#[test]
#[ignore = "started by conflicts_killed_at_every_step"]
fn child() {
    let Ok(root) = std::env::var("VIEWER_CRASH_ROOT") else {
        return;
    };
    let at: u32 = std::env::var("VIEWER_CRASH_STEP").unwrap().parse().unwrap();
    let fs = Steps(AtomicU32::new(0), move |n| {
        if n == at {
            std::process::abort();
        }
    });
    work(Path::new(&root), Box::new(fs));
}

#[test]
fn conflicts_killed_at_every_step() {
    let mut step = 0;
    let mut swapped = 0;
    loop {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        let incoming = root.join("incoming");
        std::fs::create_dir_all(&incoming).unwrap();
        for (i, bytes) in three_versions().iter().enumerate() {
            std::fs::write(incoming.join(i.to_string()), bytes).unwrap();
        }
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::conflicts::child", "--ignored"])
            .env("VIEWER_CRASH_ROOT", &root)
            .env("VIEWER_CRASH_STEP", step.to_string())
            .output()
            .unwrap()
            .status;
        let library = Library::open(&root).unwrap();
        assert_consistent(&library);
        // A file that has left the incoming folder was taken with success, so
        // the library must have it, unless it was discarded.
        let waiting = files_in(&library.incoming_dir());
        let mut held = contents(&library);
        held.extend(waiting.iter().map(|p| std::fs::read(p).unwrap()));
        let lost: Vec<usize> = (0..3)
            .filter(|i| !held.contains(&three_versions()[*i]))
            .collect();
        if root.join("discarding").exists() {
            assert!(lost.is_empty() || lost == [0], "step {step}: {lost:?}");
        } else {
            assert!(lost.is_empty(), "step {step}: {lost:?}");
        }
        if let Some(study) = library
            .studies(&StudyQuery::default())
            .unwrap()
            .rows
            .first()
        {
            let file = library.study_files(study.id).unwrap().remove(0);
            swapped += u32::from(std::fs::read(&file.path).unwrap() == three_versions()[1]);
            // A row always describes the file it points to.
            let picture = library.thumbnail(file.image, 0).unwrap();
            assert_eq!((picture.width, picture.height), (4, 4));
        }
        for path in waiting {
            library.import_received(&path).unwrap();
        }
        assert_eq!(contents(&library).len(), 3 - lost.len(), "step {step}");
        assert_consistent(&library);
        if status.success() {
            assert_eq!(lost, [0]);
            break;
        }
        step += 1;
    }
    println!("killed at {step} steps, {swapped} after the change");
    assert!(step > 60 && swapped > 3);
}

/// A library as version 1 has left it: a study with two images, and one with an image that was
/// left where it is.
pub fn version_1(folder: &Path, outside: &Path) -> PathBuf {
    let root = folder.join("old");
    std::fs::create_dir_all(root.join("files/0000")).unwrap();
    let db = rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
    db.execute_batch(crate::schema::MIGRATIONS[0]).unwrap();
    db.pragma_update(None, "user_version", 1).unwrap();
    let size = std::fs::metadata(outside).unwrap().len() as i64;
    for study in 1..=2 {
        let key = format!("test patient{study}\u{1f}id{study}\u{1f}");
        let uid = format!("1.{study}");
        db.execute(
            "INSERT INTO patient VALUES (?1, ?2, 'Test^Patient' || ?1, 'ID' || ?1, '', '', '', '')",
            rusqlite::params![study, key],
        )
        .unwrap();
        db.execute(
            "INSERT INTO study (id, patient, key, uid, date, time, description, description_fold,
                accession, accession_fold, referring, institution, modalities, date_added, comment)
             VALUES (?1, ?1, ?2, ?2, '20240115', '101500', '', '', '', '', '', '', '\\CT\\', 5,
                'old comment')",
            rusqlite::params![study, uid],
        )
        .unwrap();
        db.execute(
            "INSERT INTO series VALUES (?1, ?1, 'uid=' || ?2 || '.1|number=1', 0, '', 'CT', 1, '',
                '', '', '', '')",
            rusqlite::params![study, uid],
        )
        .unwrap();
    }
    for (id, study, number, path) in [
        (1, 1, 1, None),
        (2, 1, 2, None),
        (3, 2, 1, outside.to_str()),
    ] {
        db.execute(
            "INSERT INTO image VALUES (?1, ?2, ?2, '1.' || ?2 || '.1.' || ?3,
                '1.2.840.10008.5.1.4.1.1.2', '1.' || ?2 || '.1', 1, ?3, '1.2.840.10008.1.2.1',
                1, 4, 4, ?4, ?5, NULL, NULL)",
            rusqlite::params![id, study, number, size, path],
        )
        .unwrap();
        if path.is_none() {
            Dicom::new(1, 1, number).write(&root.join(format!("files/0000/{id:010x}.dcm")));
        }
    }
    db.execute("INSERT INTO key_image VALUES (1, 0)", [])
        .unwrap();
    db.execute("INSERT INTO pending VALUES (64)", []).unwrap();
    db.execute("DELETE FROM pending", []).unwrap();
    root
}

/// A database as the first version made it, with real files.
#[test]
fn a_version_1_database_is_upgraded() {
    let t = Setup::new();
    let indexed = t.add("indexed", &Dicom::new(2, 1, 1));
    let outside = indexed.canonicalize().unwrap();
    for i in 1..=2 {
        t.add(&format!("copy{i}"), &Dicom::new(1, 1, i));
    }
    let root = version_1(t.dir.path(), &outside);

    let library = Library::open(&root).unwrap();
    let db = rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, crate::schema::MIGRATIONS.len() as i64);
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.comment == "old comment"));
    assert_eq!(contents(&library).len(), 3);
    assert_consistent(&library);
    // Everything is still known, whether copied or indexed.
    let again = import(&library, t.source(), ImportMode::Copy);
    assert_eq!((again.duplicates, again.done()), (3, 3));
    let again = import(&library, indexed.clone(), ImportMode::Index);
    assert_eq!((again.duplicates, again.done()), (1, 1));
    // Without a recorded hash a damaged file cannot be told from another
    // version, so both are kept.
    let path = |id| library.image_file(ImageId(id)).unwrap().path;
    damage(&path(2));
    conflict_of(receive(&library, "x", &Dicom::new(1, 1, 2).bytes()));
    // One that is gone is replaced as before.
    std::fs::remove_file(path(2)).unwrap();
    let got = receive(&library, "x", &Dicom::new(1, 1, 2).pixel(0, 5).bytes());
    assert!(matches!(got, Received::Imported { .. }));
    let other = Dicom::new(1, 1, 1).pixel(0, 9);
    let id = conflict_of(receive(&library, "x", &other.bytes()));
    let replaced = library.use_new(id).unwrap();
    assert_eq!(replaced.image, ImageId(1));
    let study = replaced.study;
    assert_eq!(library.key_images(study).unwrap()[0].image, ImageId(1));
    assert!(contents(&library).contains(&Dicom::new(1, 1, 1).bytes()));
    assert_consistent(&library);
    drop(library);
    assert_consistent(&Library::open(&root).unwrap());
}
