//! Files with albums: those of Horos, and our own there and back.

mod common;

use common::*;
use viewer_library::*;
use viewer_migrate::*;

/// After `saveAlbumsToPath:` of Horos (DicomDatabase.mm), with all keys that it can have and in
/// the form of `writeToFile:atomically:` of macOS, tabs and order included. One album is known here, one study is not, and one has another patient.
const HOROS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<array>
	<dict>
		<key>name</key>
		<string>Just Added (last hour)</string>
		<key>predicateString</key>
		<string>(dateAdded &gt;= $NSDATE_LASTHOUR)</string>
		<key>smartAlbum</key>
		<true/>
	</dict>
	<dict>
		<key>name</key>
		<string>By name</string>
		<key>predicateString</key>
		<string>name CONTAINS[cd] "x"</string>
		<key>smartAlbum</key>
		<true/>
	</dict>
	<dict>
		<key>name</key>
		<string>Teaching &amp; Übung</string>
		<key>studies</key>
		<array>
			<dict>
				<key>accessionNumber</key>
				<string>A1</string>
				<key>date</key>
				<date>2020-01-02T03:04:05Z</date>
				<key>dateOfBirth</key>
				<date>1949-12-31T23:00:00Z</date>
				<key>modality</key>
				<string>CT\SR</string>
				<key>name</key>
				<string>Thorax</string>
				<key>patientID</key>
				<string>P1</string>
				<key>patientName</key>
				<string>Example One</string>
				<key>patientUID</key>
				<string>EXAMPLE ONE-P1-19500101</string>
				<key>studyInstanceUID</key>
				<string>2.25.1</string>
			</dict>
			<dict>
				<key>patientID</key>
				<string>SOMEBODY ELSE</string>
				<key>studyInstanceUID</key>
				<string>2.25.2</string>
			</dict>
			<dict>
				<key>studyInstanceUID</key>
				<string>2.25.999</string>
			</dict>
			<dict>
				<key>studyInstanceUID</key>
				<string>2.25.3</string>
			</dict>
		</array>
	</dict>
	<dict>
		<key>name</key>
		<string>There</string>
		<key>studies</key>
		<array/>
	</dict>
</array>
</plist>
"#;

fn library(folder: &std::path::Path) -> Library {
    let library = Library::open(folder.join("library")).unwrap();
    let source = folder.join("source");
    std::fs::create_dir_all(&source).unwrap();
    for study in 1..=3 {
        Slice::new(study, 1, 1).write(&source.join(format!("{study}.dcm")));
    }
    let options = ImportOptions {
        min_free_bytes: 0,
        ..Default::default()
    };
    let summary = library.import(vec![source], options).unwrap().wait();
    assert_eq!(summary.unwrap().imported, 3);
    library
}

fn study(library: &Library, n: u32) -> StudyRow {
    let uid = format!("2.25.{n}");
    library
        .studies_by_study_instance_uid(&uid)
        .unwrap()
        .remove(0)
}

fn inside(library: &Library, name: &str) -> Vec<StudyId> {
    let albums = library.albums().unwrap();
    let album = albums.iter().find(|a| a.name == name).unwrap().id;
    let query = StudyQuery {
        album: Some(album),
        ..Default::default()
    };
    let mut all: Vec<_> = library.studies(&query).unwrap().rows;
    all.sort_by_key(|r| r.id);
    all.iter().map(|r| r.id).collect()
}

#[test]
fn a_file_of_horos() {
    let dir = tempfile::tempdir().unwrap();
    let library = library(dir.path());
    let first = study(&library, 1);
    let file = dir.path().join("DatabaseAlbums.albums");
    std::fs::write(&file, HOROS.replace("P1", &first.patient_id)).unwrap();
    let there = library.create_album("There").unwrap();

    let read = read_albums(&file, &library, vec![0]).unwrap();
    let coming = compare_albums(&read, &library).unwrap();
    // Looking changes nothing.
    assert_eq!(library.albums().unwrap().len(), 1);
    let steps: Vec<_> = coming.iter().map(|a| (a.name.as_str(), &a.step)).collect();
    assert_eq!(
        steps,
        [
            ("Just Added (last hour)", &AlbumStep::New),
            ("By name", &AlbumStep::NotReadable(NotExact::Text)),
            ("Teaching & \u{dc}bung", &AlbumStep::New),
            ("There", &AlbumStep::Joins(there)),
        ]
    );
    let teaching = &coming[2];
    assert_eq!((teaching.missing, teaching.other_patient), (1, 1));
    let third = study(&library, 3).id;
    assert_eq!(teaching.studies, [first.id, third]);
    let mut both = [first.id, third];
    both.sort();

    assert_eq!(add_albums(&library, &coming).unwrap(), 2);
    assert_eq!(inside(&library, "Teaching & \u{dc}bung"), both);
    let added = library.albums().unwrap();
    let hour = StudyFilter {
        added_within_hours: Some(1),
        ..Default::default()
    };
    let rule = added.iter().find(|a| a.name.starts_with("Just")).unwrap();
    assert_eq!(rule.kind, AlbumKind::Smart(hour));

    // The same question again adds nothing, and what is asked anew has nothing to add.
    assert_eq!(add_albums(&library, &coming).unwrap(), 0);
    let again = compare_albums(&read, &library).unwrap();
    assert!(again.iter().all(|a| !a.changes()));
    assert_eq!(again[2].there, 2);
    // One study was taken out meanwhile: it comes back, and only that.
    let album = added
        .iter()
        .find(|a| a.name.starts_with("Teach"))
        .unwrap()
        .id;
    library.remove_from_album(album, &[third]).unwrap();
    let again = compare_albums(&read, &library).unwrap();
    assert_eq!(again[2].step, AlbumStep::Joins(album));
    assert_eq!(again[2].studies, [third]);
}

#[test]
fn there_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let library = library(dir.path());
    let ids: Vec<StudyId> = (1..=3).map(|n| study(&library, n).id).collect();
    let manual = library.create_album("A <&> \"B\"").unwrap();
    library.add_to_album(manual, &ids[..2]).unwrap();
    // The one that is merged is in the album by itself.
    library.merge_studies(ids[0], &[ids[2]]).unwrap();
    library.add_to_album(manual, &[ids[2]]).unwrap();
    let filter = StudyFilter {
        patient_name: "m\u{fc}ller".into(),
        ..Default::default()
    };
    library.create_smart_album("Name", &filter).unwrap();
    let file = dir.path().join("a.albums");
    std::fs::write(&file, "what was there before").unwrap();
    let saved = save_albums(&library, &file, &|_, _| None).unwrap();
    assert_eq!(
        (saved.albums, saved.studies, saved.not_for_horos),
        (2, 3, 1)
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 3);

    for album in library.albums().unwrap() {
        library.delete_album(album.id).unwrap();
    }
    library.unmerge(&[ids[2]]).unwrap();
    let read = read_albums(&file, &library, vec![0]).unwrap();
    let coming = compare_albums(&read, &library).unwrap();
    assert_eq!(add_albums(&library, &coming).unwrap(), 2);
    let mut all = ids.clone();
    all.sort();
    assert_eq!(inside(&library, "A <&> \"B\""), all);
    let kinds: Vec<_> = library
        .albums()
        .unwrap()
        .into_iter()
        .map(|a| a.kind)
        .collect();
    assert_eq!(kinds, [AlbumKind::Manual, AlbumKind::Smart(filter)]);

    let error = |text: &str| {
        std::fs::write(&file, text).unwrap();
        read_albums(&file, &library, vec![0])
            .err()
            .unwrap()
            .to_string()
    };
    let none = "this is not a file with albums, or it is damaged";
    for text in [
        "",
        "{}",
        "<plist><dict/></plist>",
        "<plist><array><dict/></array></plist>",
    ] {
        assert_eq!(error(text), none);
    }
}

/// `plistlib` of Python reads what is written here, and `plutil` where there is one.
#[test]
#[ignore = "needs Python"]
fn a_second_reader() {
    let dir = tempfile::tempdir().unwrap();
    let library = library(dir.path());
    let album = library.create_album("Gr\u{f6}\u{df}e <1>").unwrap();
    library
        .add_to_album(album, &[study(&library, 2).id])
        .unwrap();
    let file = dir.path().join("a.albums");
    save_albums(&library, &file, &|date, _| {
        (date == study_date(2)).then_some(0)
    })
    .unwrap();
    let script = "import plistlib, sys\n\
                  [a] = plistlib.load(open(sys.argv[1], 'rb'))\n\
                  [s] = a['studies']\n\
                  assert a['name'] == 'Gr\u{f6}\u{df}e <1>'\n\
                  assert s['studyInstanceUID'] == '2.25.2' and s['date'].year == 1970\n";
    let done = std::process::Command::new("python3")
        .args(["-I", "-c", script])
        .arg(&file)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}
