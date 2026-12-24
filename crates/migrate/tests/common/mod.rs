//! Makes databases like those of Horos, with made-up patients. The tables are as Core Data
//! creates them for the model of Horos 4.0.1 (`DB_VERSION` 2.5).

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use viewer_library::Library;
use viewer_migrate::{OpenOptions, Options, Report, Source, migrate, records_dir};

pub const SCHEMA: &str = "
CREATE TABLE ZALBUM ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZINDEX INTEGER, ZSMARTALBUM INTEGER, ZNAME VARCHAR, ZPREDICATESTRING VARCHAR );
CREATE TABLE Z_1STUDIES ( Z_1ALBUMS INTEGER, Z_5STUDIES INTEGER, PRIMARY KEY (Z_1ALBUMS, Z_5STUDIES) );
CREATE TABLE ZIMAGE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZFRAMEID INTEGER, ZGENERATEDBYOSIRIX INTEGER, ZINSTANCENUMBER INTEGER, ZPATHNUMBER INTEGER, ZSTOREDHEIGHT INTEGER, ZSTOREDINDATABASEFOLDER INTEGER, ZSTOREDISKEYIMAGE INTEGER, ZSTOREDMOUNTEDVOLUME INTEGER, ZSTOREDNUMBEROFFRAMES INTEGER, ZSTOREDNUMBEROFSERIES INTEGER, ZSTOREDWIDTH INTEGER, ZXFLIPPED INTEGER, ZYFLIPPED INTEGER, ZSERIES INTEGER, ZDATE TIMESTAMP, ZROTATIONANGLE FLOAT, ZSCALE FLOAT, ZSLICELOCATION FLOAT, ZWINDOWLEVEL FLOAT, ZWINDOWWIDTH FLOAT, ZXOFFSET FLOAT, ZYOFFSET FLOAT, ZZOOM FLOAT, ZCOMMENT VARCHAR, ZCOMMENT2 VARCHAR, ZCOMMENT3 VARCHAR, ZCOMMENT4 VARCHAR, ZPATHSTRING VARCHAR, ZSTATETEXT VARCHAR, ZSTOREDEXTENSION VARCHAR, ZSTOREDFILETYPE VARCHAR, ZSTOREDMODALITY VARCHAR, ZCOMPRESSEDSOPINSTANCEUID BLOB );
CREATE TABLE ZLOGENTRY ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZNUMBERERROR INTEGER, ZMESSAGE VARCHAR );
CREATE TABLE ZSERIES ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZDISPLAYSTYLE INTEGER, ZID INTEGER, ZKEYSERIES INTEGER, ZNUMBEROFIMAGES INTEGER, ZNUMBEROFKEYIMAGES INTEGER, ZSTATETEXT INTEGER, ZXFLIPPED INTEGER, ZYFLIPPED INTEGER, ZSTUDY INTEGER, ZDATE TIMESTAMP, ZDATEADDED TIMESTAMP, ZDATEOPENED TIMESTAMP, ZROTATIONANGLE FLOAT, ZSCALE FLOAT, ZWINDOWLEVEL FLOAT, ZWINDOWWIDTH FLOAT, ZXOFFSET FLOAT, ZYOFFSET FLOAT, ZCOMMENT VARCHAR, ZCOMMENT2 VARCHAR, ZCOMMENT3 VARCHAR, ZCOMMENT4 VARCHAR, ZMODALITY VARCHAR, ZNAME VARCHAR, ZSERIESDICOMUID VARCHAR, ZSERIESDESCRIPTION VARCHAR, ZSERIESINSTANCEUID VARCHAR, ZSERIESSOPCLASSUID VARCHAR, ZTHUMBNAIL BLOB );
CREATE TABLE ZSTUDY ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZEXPANDED INTEGER, ZHASDICOM INTEGER, ZLOCKEDSTUDY INTEGER, ZNUMBEROFIMAGES INTEGER, ZSTATETEXT INTEGER, ZDATE TIMESTAMP, ZDATEADDED TIMESTAMP, ZDATEOFBIRTH TIMESTAMP, ZDATEOPENED TIMESTAMP, ZACCESSIONNUMBER VARCHAR, ZCOMMENT VARCHAR, ZCOMMENT2 VARCHAR, ZCOMMENT3 VARCHAR, ZCOMMENT4 VARCHAR, ZDICTATEURL VARCHAR, ZID VARCHAR, ZINSTITUTIONNAME VARCHAR, ZMODALITY VARCHAR, ZNAME VARCHAR, ZPATIENTID VARCHAR, ZPATIENTSEX VARCHAR, ZPATIENTUID VARCHAR, ZPERFORMINGPHYSICIAN VARCHAR, ZREFERRINGPHYSICIAN VARCHAR, ZREPORTURL VARCHAR, ZSTUDYINSTANCEUID VARCHAR, ZSTUDYNAME VARCHAR, ZWINDOWSSTATE BLOB );
CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER PRIMARY KEY, Z_NAME VARCHAR, Z_SUPER INTEGER, Z_MAX INTEGER);
CREATE TABLE Z_METADATA (Z_VERSION INTEGER PRIMARY KEY, Z_UUID VARCHAR(255), Z_PLIST BLOB);
CREATE TABLE Z_MODELCACHE (Z_CONTENT BLOB);
INSERT INTO Z_PRIMARYKEY VALUES (1, 'Album', 0, 9), (2, 'Image', 0, 99), (3, 'LogEntry', 0, 0), (4, 'Series', 0, 99), (5, 'Study', 0, 99);
";

const CT: &str = "1.2.840.10008.5.1.4.1.1.2";
const BASIC_TEXT_SR: &str = "1.2.840.10008.5.1.4.1.1.88.11";

fn put(obj: &mut InMemDicomObject, tag: Tag, vr: VR, value: impl Into<PrimitiveValue>) {
    obj.put(DataElement::new(tag, vr, value.into()));
}

fn put_items(obj: &mut InMemDicomObject, tag: Tag, items: Vec<InMemDicomObject>) {
    obj.put(DataElement::new(tag, VR::SQ, DataSetSequence::from(items)));
}

fn write(obj: InMemDicomObject, class: &str, uid: &str, path: &Path) {
    let meta = FileMetaTableBuilder::new()
        .media_storage_sop_class_uid(class)
        .media_storage_sop_instance_uid(uid)
        .transfer_syntax("1.2.840.10008.1.2.1");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    obj.with_meta(meta).unwrap().write_to_file(path).unwrap();
}

/// A slice of 4 by 4 pixels of study `2.25.<study>`.
#[derive(Clone)]
pub struct Slice {
    pub study: u32,
    pub series: u32,
    pub image: u32,
    pub patient: String,
    pub modality: &'static str,
    pub frames: u16,
    /// Changes the pixels.
    pub shade: u8,
}

impl Slice {
    pub fn new(study: u32, series: u32, image: u32) -> Self {
        Self {
            study,
            series,
            image,
            patient: format!("Test^Patient{study}"),
            modality: "CT",
            frames: 1,
            shade: 0,
        }
    }

    pub fn uid(&self) -> String {
        format!("2.25.{}.{}.{}", self.study, self.series, self.image)
    }

    pub fn write(&self, path: &Path) {
        let mut o = InMemDicomObject::new_empty();
        let o_ = &mut o;
        let study = format!("2.25.{}", self.study);
        put(o_, tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192");
        put(o_, tags::SOP_CLASS_UID, VR::UI, CT);
        put(o_, tags::SOP_INSTANCE_UID, VR::UI, self.uid());
        put(o_, tags::STUDY_DATE, VR::DA, study_date(self.study));
        put(o_, tags::STUDY_TIME, VR::TM, "101500");
        put(o_, tags::MODALITY, VR::CS, self.modality);
        put(o_, tags::PATIENT_NAME, VR::PN, self.patient.as_str());
        put(o_, tags::PATIENT_ID, VR::LO, format!("ID{}", self.study));
        put(o_, tags::STUDY_INSTANCE_UID, VR::UI, study.as_str());
        let series = format!("{study}.{}", self.series);
        put(o_, tags::SERIES_INSTANCE_UID, VR::UI, series);
        put(o_, tags::SERIES_NUMBER, VR::IS, self.series.to_string());
        put(o_, tags::INSTANCE_NUMBER, VR::IS, self.image.to_string());
        if self.frames > 1 {
            put(o_, tags::NUMBER_OF_FRAMES, VR::IS, self.frames.to_string());
        } else {
            let position = format!("0\\0\\{}", self.image);
            put(o_, tags::IMAGE_POSITION_PATIENT, VR::DS, position);
            put(
                o_,
                tags::IMAGE_ORIENTATION_PATIENT,
                VR::DS,
                "1\\0\\0\\0\\1\\0",
            );
        }
        put(o_, tags::SAMPLES_PER_PIXEL, VR::US, 1u16);
        put(o_, tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2");
        put(o_, tags::ROWS, VR::US, 4u16);
        put(o_, tags::COLUMNS, VR::US, 4u16);
        put(o_, tags::PIXEL_SPACING, VR::DS, "1\\1");
        put(o_, tags::BITS_ALLOCATED, VR::US, 8u16);
        put(o_, tags::BITS_STORED, VR::US, 8u16);
        put(o_, tags::HIGH_BIT, VR::US, 7u16);
        put(o_, tags::PIXEL_REPRESENTATION, VR::US, 0u16);
        let pixels = vec![self.shade; 16 * usize::from(self.frames)];
        put(
            o_,
            tags::PIXEL_DATA,
            VR::OB,
            PrimitiveValue::U8(pixels.into()),
        );
        write(o, CT, &self.uid(), path);
    }
}

/// Study 1 is of 2020-01-01, study 2 of 2020-01-02 and so on, all at 10:15.
pub fn study_date(study: u32) -> String {
    format!("202001{study:02}")
}

/// The same moment as Horos stores it, on a Mac that is five and a half hours ahead of UTC.
pub fn study_time(study: u32) -> i64 {
    // 2020-01-01 00:00 UTC in seconds since 2001-01-01.
    599_529_600 + i64::from(study - 1) * 86_400 + 10 * 3600 + 15 * 60 - 19_800
}

fn concept(value: &str, meaning: &str) -> InMemDicomObject {
    let mut code = InMemDicomObject::new_empty();
    put(&mut code, tags::CODE_VALUE, VR::SH, value);
    put(&mut code, tags::CODING_SCHEME_DESIGNATOR, VR::SH, "99HUG");
    put(&mut code, tags::CODE_MEANING, VR::LO, meaning);
    code
}

/// One ROI as Horos stores it, after `SRAnnotation.mm`. The archive is one of the emulated
/// ones of `viewer-roi`.
pub fn write_roi(study: u32, uid: &str, image: &str, path: &Path) {
    let archive = include_bytes!("../../../roi/tests/fixtures/v11.bin");
    write_roi_with(study, uid, image, path, archive);
}

pub fn write_roi_with(study: u32, uid: &str, image: &str, path: &Path, archive: &[u8]) {
    let mut o = InMemDicomObject::new_empty();
    put(&mut o, tags::SOP_CLASS_UID, VR::UI, BASIC_TEXT_SR);
    put(&mut o, tags::SOP_INSTANCE_UID, VR::UI, uid);
    put(&mut o, tags::STUDY_DATE, VR::DA, study_date(study));
    put(&mut o, tags::STUDY_TIME, VR::TM, "101500");
    put(&mut o, tags::MODALITY, VR::CS, "SR");
    put(
        &mut o,
        tags::PATIENT_NAME,
        VR::PN,
        format!("Test^Patient{study}"),
    );
    put(&mut o, tags::PATIENT_ID, VR::LO, format!("ID{study}"));
    put(&mut o, tags::SERIES_DESCRIPTION, VR::LO, "OsiriX ROI SR");
    put(
        &mut o,
        tags::STUDY_INSTANCE_UID,
        VR::UI,
        format!("2.25.{study}"),
    );
    put(
        &mut o,
        tags::SERIES_INSTANCE_UID,
        VR::UI,
        format!("2.25.{study}.5002"),
    );
    put(&mut o, tags::SERIES_NUMBER, VR::IS, "5002");
    put(&mut o, tags::INSTANCE_NUMBER, VR::IS, "0");
    put(&mut o, tags::VALUE_TYPE, VR::CS, "CONTAINER");
    let title = concept("1", "ROI Annotations");
    put_items(&mut o, tags::CONCEPT_NAME_CODE_SEQUENCE, vec![title]);
    let mut target = InMemDicomObject::new_empty();
    put(&mut target, tags::REFERENCED_SOP_CLASS_UID, VR::UI, CT);
    put(
        &mut target,
        tags::REFERENCED_SOP_INSTANCE_UID,
        VR::UI,
        image,
    );
    let mut item = InMemDicomObject::new_empty();
    put(&mut item, tags::RELATIONSHIP_TYPE, VR::CS, "CONTAINS");
    put(&mut item, tags::VALUE_TYPE, VR::CS, "IMAGE");
    let name = concept("IHE.10", "Image Reference");
    put_items(&mut item, tags::CONCEPT_NAME_CODE_SEQUENCE, vec![name]);
    put_items(&mut item, tags::REFERENCED_SOP_SEQUENCE, vec![target]);
    put_items(&mut o, tags::CONTENT_SEQUENCE, vec![item]);
    let mut archive = archive.to_vec();
    if archive.len() % 2 == 1 {
        archive.push(0);
    }
    let archive = PrimitiveValue::U8(archive.into());
    put(&mut o, tags::ENCAPSULATED_DOCUMENT, VR::OB, archive);
    write(o, BASIC_TEXT_SR, uid, path);
}

/// As `sopInstanceUIDEncode` in `DicomImage.m`.
pub fn packed(uid: &str) -> Vec<u8> {
    let half = |c: Option<&u8>| match c {
        None => 0,
        Some(b'.') => 11,
        Some(c) => c - b'0' + 1,
    };
    let pairs = uid.as_bytes().chunks(2);
    pairs
        .map(|p| half(p.first()) << 4 | half(p.get(1)))
        .collect()
}

/// A folder `Horos Data` in a temporary one, and a library beside it.
pub struct Mac {
    pub temp: tempfile::TempDir,
}

impl Mac {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("disk/Horos Data");
        for inner in ["DATABASE.noindex/10000", "REPORTS", "INCOMING.noindex"] {
            std::fs::create_dir_all(folder.join(inner)).unwrap();
        }
        std::fs::write(folder.join("DB_VERSION"), "2.5").unwrap();
        let mac = Self { temp };
        mac.sql(SCHEMA);
        mac
    }

    /// Closed again after every use: on Windows an open one is locked, and refused.
    pub fn db(&self) -> Connection {
        Connection::open(self.folder().join("Database.sql")).unwrap()
    }

    pub fn folder(&self) -> PathBuf {
        self.temp.path().join("disk/Horos Data")
    }

    pub fn file(&self, number: u32) -> PathBuf {
        let folder = self.folder().join("DATABASE.noindex");
        let inner = (number / 10_000 + 1) * 10_000;
        folder.join(inner.to_string()).join(format!("{number}.dcm"))
    }

    pub fn library(&self) -> Library {
        Library::open(self.temp.path().join("library")).unwrap()
    }

    pub fn sql(&self, sql: &str) {
        self.db().execute_batch(sql).unwrap();
    }

    pub fn study(&self, study: u32) {
        self.db()
            .execute(
                "INSERT INTO ZSTUDY (Z_PK, Z_ENT, ZSTATETEXT, ZDATE, ZDATEADDED, ZMODALITY, ZNAME,
                 ZPATIENTID, ZSTUDYINSTANCEUID) VALUES (?1, 5, 0, ?2, 8e8, 'CT', ?3, ?4, ?5)",
                params![
                    study,
                    study_time(study),
                    format!("Test^Patient{study}"),
                    format!("ID{study}"),
                    format!("2.25.{study}")
                ],
            )
            .unwrap();
    }

    /// The key is 100 times the study plus the number.
    pub fn series(&self, study: u32, series: u32) {
        self.db()
            .execute(
                "INSERT INTO ZSERIES (Z_PK, Z_ENT, ZID, ZSTUDY, ZMODALITY, ZNAME)
                 VALUES (?1, 4, ?2, ?3, 'CT', 'series')",
                params![study * 100 + series, series, study],
            )
            .unwrap();
    }

    pub fn image(&self, series: u32, uid: &str, number: u32) {
        self.db()
            .execute(
                "INSERT INTO ZIMAGE (Z_PK, Z_ENT, ZSERIES, ZPATHNUMBER, ZCOMPRESSEDSOPINSTANCEUID)
                 VALUES (?1, 2, ?2, ?1, ?3)",
                params![number, series, packed(uid)],
            )
            .unwrap();
    }

    /// Writes the file and its rows. The number is that of the file and of its row.
    pub fn slice(&self, slice: &Slice, number: u32) {
        slice.write(&self.file(number));
        self.image(slice.study * 100 + slice.series, &slice.uid(), number);
    }

    /// Four studies with two series of three images. File numbers are 1 to 24.
    pub fn filled() -> Self {
        let mac = Self::new();
        for study in 1..=4 {
            mac.study(study);
            for series in 1..=2 {
                mac.series(study, series);
                for image in 1..=3 {
                    let number = (study - 1) * 6 + (series - 1) * 3 + image;
                    mac.slice(&Slice::new(study, series, image), number);
                }
            }
        }
        mac
    }

    /// Also albums, comments, states, a lock, key images, an ROI and a report.
    pub fn complete() -> Self {
        let mac = Self::filled();
        mac.sql(
            "UPDATE ZSTUDY SET ZCOMMENT = 'größer Δ', ZSTATETEXT = 2, ZDATEOPENED = 800000100
                WHERE Z_PK = 1;
             UPDATE ZSTUDY SET ZLOCKEDSTUDY = 1, ZSTATETEXT = 4, ZCOMMENT2 = 'second' WHERE Z_PK = 2;
             UPDATE ZSERIES SET ZCOMMENT = 'of a series' WHERE Z_PK = 102;
             UPDATE ZIMAGE SET ZSTOREDISKEYIMAGE = 1 WHERE Z_PK IN (2, 5, 13);
             UPDATE ZSTUDY SET ZREPORTURL = 'REPORTS/report 1.rtf' WHERE Z_PK = 1;
             INSERT INTO ZALBUM (Z_PK, ZINDEX, ZSMARTALBUM, ZNAME, ZPREDICATESTRING) VALUES
                (1, 2, 0, 'Übung β', NULL),
                (2, 1, 0, 'Album A', NULL),
                (3, 3, 1, 'Smart CT', 'modality CONTAINS \"CT\"'),
                (4, 4, 1, 'Smart name', 'name CONTAINS[cd] \"PATIENT3\"'),
                (5, 5, 1, 'Smart days', 'date >= CAST(599596200.000000, \"NSDate\")'),
                (6, 6, 1, 'Today', '(date >= $NSDATE_TODAY)'),
                (7, 7, 1, 'Strange', 'noFiles.@max > 3'),
                (8, 8, 1, 'Just Added', '(dateAdded >= $NSDATE_YEAR)');
             INSERT INTO Z_1STUDIES VALUES (1, 1), (1, 3), (2, 2);",
        );
        std::fs::write(mac.folder().join("REPORTS/report 1.rtf"), "{\\rtf1 one}").unwrap();
        mac.series(1, 50);
        mac.sql("UPDATE ZSERIES SET ZID = 5002, ZNAME = 'OsiriX ROI SR', ZMODALITY = 'SR' WHERE Z_PK = 150");
        write_roi(1, "2.25.1.50.1", "2.25.1.1.2", &mac.file(50));
        mac.image(150, "2.25.1.50.1", 50);
        mac
    }

    pub fn open(&self, library: &Library) -> Source {
        Source::open(
            &self.folder(),
            &records_dir(library),
            &OpenOptions::default(),
        )
        .unwrap()
    }

    pub fn migrate(&self, library: &Library) -> Report {
        let before = tree(&self.folder());
        let source = self.open(library);
        let no = AtomicBool::new(false);
        let report = migrate(&source, library, &Options::default(), &no, &mut |_| {}).unwrap();
        assert!(before == tree(&self.folder()), "the source has changed");
        assert!(report.source_unchanged);
        assert!(report.adds_up(), "{report:?}");
        report
    }
}

/// Every file below a folder with its hash and time.
pub fn tree(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let time = folder.metadata().unwrap().modified().unwrap();
        out.insert(folder.clone(), (Vec::new(), time));
        for entry in folder.read_dir().unwrap() {
            let path = entry.unwrap().path();
            let meta = path.symlink_metadata().unwrap();
            if meta.is_dir() {
                folders.push(path);
            } else if meta.is_file() {
                let hash = Sha256::digest(std::fs::read(&path).unwrap());
                out.insert(path, (hash.to_vec(), meta.modified().unwrap()));
            }
        }
    }
    out
}

/// All that the library shows, without ids, to compare two libraries.
pub fn contents(library: &Library) -> Vec<String> {
    let mut out = Vec::new();
    let uid_of = |id| {
        let study = library.study(id).unwrap().unwrap();
        study.study_instance_uid.unwrap()
    };
    let all = library.studies(&Default::default()).unwrap();
    for study in all.rows {
        let uid = uid_of(study.id);
        out.push(format!(
            "study {uid} {:?} {:?} {} images {} conflicts {}",
            study.status, study.comment, study.locked, study.image_count, study.conflict_count
        ));
        out.push(format!(
            "dates {uid} {} {:?}",
            study.date_added, study.date_opened
        ));
        for note in library.notes(study.id).unwrap() {
            out.push(format!("note {uid} {} {}", note.title, note.text));
        }
        for file in library.attachments(study.id).unwrap() {
            let text = std::fs::read(&file.path).unwrap();
            out.push(format!("report {uid} {} {}", file.name, text.len()));
        }
        for series in library.series(study.id).unwrap() {
            out.push(format!(
                "series {:?} {:?} {}",
                series.series_instance_uids, series.comment, series.image_count
            ));
        }
        for key in library.key_images(study.id).unwrap() {
            let file = library.image_file(key.image).unwrap();
            out.push(format!(
                "key {} {}",
                file.sop_instance_uid.unwrap(),
                key.source.frame
            ));
        }
    }
    for album in library.albums().unwrap() {
        let page = library.studies(&viewer_library::StudyQuery {
            album: Some(album.id),
            ..Default::default()
        });
        let mut studies: Vec<_> = page.unwrap().rows.iter().map(|s| uid_of(s.id)).collect();
        studies.sort();
        out.push(format!(
            "album {} {:?} {studies:?}",
            album.name,
            match &album.kind {
                viewer_library::AlbumKind::Smart(_) => "smart",
                _ => "manual",
            }
        ));
    }
    out.sort();
    out
}
