//! For the part `migrate` of the flow. Studies are numbered from 9000.
//!
//! Beside the folder is another one, with `-horos` at the end of its name, that holds a
//! database like that of Horos 4.0.1 on a Mac. It has one study that is also in the library.

use super::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files, horos_rois, numbered_slices};
use rusqlite::{Connection, params};
use std::io::Error;
use std::path::{Path, PathBuf};

/// Only what the program reads. Core Data also makes tables and columns for itself.
const SCHEMA: &str = "
CREATE TABLE ZALBUM (Z_PK INTEGER PRIMARY KEY, ZINDEX INTEGER, ZSMARTALBUM INTEGER,
    ZNAME VARCHAR, ZPREDICATESTRING VARCHAR);
CREATE TABLE Z_1STUDIES (Z_1ALBUMS INTEGER, Z_5STUDIES INTEGER,
    PRIMARY KEY (Z_1ALBUMS, Z_5STUDIES));
CREATE TABLE ZIMAGE (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZFRAMEID INTEGER,
    ZPATHNUMBER INTEGER, ZSTOREDINDATABASEFOLDER INTEGER, ZSTOREDISKEYIMAGE INTEGER,
    ZSERIES INTEGER, ZCOMMENT VARCHAR, ZCOMMENT2 VARCHAR, ZCOMMENT3 VARCHAR, ZCOMMENT4 VARCHAR,
    ZPATHSTRING VARCHAR, ZSTATETEXT VARCHAR, ZSTOREDEXTENSION VARCHAR,
    ZCOMPRESSEDSOPINSTANCEUID BLOB);
CREATE TABLE ZSERIES (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZID INTEGER, ZSTATETEXT INTEGER,
    ZSTUDY INTEGER, ZDATE TIMESTAMP, ZWINDOWLEVEL FLOAT, ZWINDOWWIDTH FLOAT, ZCOMMENT VARCHAR,
    ZCOMMENT2 VARCHAR, ZCOMMENT3 VARCHAR, ZCOMMENT4 VARCHAR, ZMODALITY VARCHAR, ZNAME VARCHAR,
    ZSERIESDICOMUID VARCHAR, ZSERIESDESCRIPTION VARCHAR);
CREATE TABLE ZSTUDY (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZLOCKEDSTUDY INTEGER,
    ZSTATETEXT INTEGER, ZDATE TIMESTAMP, ZDATEADDED TIMESTAMP, ZDATEOFBIRTH TIMESTAMP,
    ZDATEOPENED TIMESTAMP, ZACCESSIONNUMBER VARCHAR, ZCOMMENT VARCHAR, ZCOMMENT2 VARCHAR,
    ZCOMMENT3 VARCHAR, ZCOMMENT4 VARCHAR, ZDICTATEURL VARCHAR, ZID VARCHAR,
    ZINSTITUTIONNAME VARCHAR, ZMODALITY VARCHAR, ZNAME VARCHAR, ZPATIENTID VARCHAR,
    ZPATIENTSEX VARCHAR, ZPATIENTUID VARCHAR, ZPERFORMINGPHYSICIAN VARCHAR,
    ZREFERRINGPHYSICIAN VARCHAR, ZREPORTURL VARCHAR, ZSTUDYINSTANCEUID VARCHAR,
    ZSTUDYNAME VARCHAR, ZWINDOWSSTATE BLOB);
";

const SR_CLASS: &str = "1.2.840.10008.5.1.4.1.1.88.11";
/// One triangle, all kinds that Horos has, and one line with a comment. Made up, see the
/// `README.md` there.
const TRIANGLE: &[u8] = include_bytes!("../../../roi/tests/fixtures/v11.bin");
const ALL_KINDS: &[u8] = include_bytes!("../../../roi/tests/fixtures/all_types_v11.bin");
const LINE: &[u8] = include_bytes!("../../../roi/tests/fixtures/rich_v11.bin");
/// Study, image in its first series, and the ROIs. Two files are for one image, and one image
/// is missing.
const ROIS: [(usize, u32, &[u8]); 4] = [
    (1, 4, ALL_KINDS),
    (1, 5, TRIANGLE),
    (1, 5, LINE),
    (5, 1, TRIANGLE),
];

const NAMES: [&str; 6] = ["Moved", "Two", "Three", "Four", "Five", "Six"];

/// Where the database for this folder is.
pub fn horos(folder: &Path) -> PathBuf {
    let mut name = folder.file_name().unwrap_or_default().to_owned();
    name.push("-horos");
    folder.with_file_name(name).join("Horos Data")
}

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 9000, NAMES[0])?;
    let count = files.count;
    let base = horos(folder);
    Ok(count + database(&base).map_err(Error::other)?)
}

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// Horos packs two characters of a UID into a byte.
fn packed(uid: &str) -> Vec<u8> {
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

/// Six studies with two series of eight images. The first image of the last study is missing.
fn database(base: &Path) -> Result<usize, Failure> {
    std::fs::create_dir_all(base.join("REPORTS"))?;
    std::fs::write(base.join("DB_VERSION"), "2.5")?;
    std::fs::write(
        base.join("REPORTS/Report Two.rtf"),
        "{\\rtf1\\ansi Made-up report. Nothing here is about a patient.}",
    )?;
    // Horos has not ended properly.
    std::fs::write(base.join("Loading"), "")?;
    let mut images = Files::new(base);
    let path = base.join("Database.sql");
    let mut db = Connection::open(path)?;
    let tx = db.transaction()?;
    tx.execute_batch(SCHEMA)?;
    let mut number = 0;
    for (n, name) in NAMES.iter().enumerate() {
        let (key, study) = (n as i64 + 1, 9000 + n as u32);
        let date = format!("2026070{}", n + 1);
        // 2026-07-01 10:15, in seconds since 2001.
        let time = 804_593_700.0 + n as f64 * 86_400.0;
        tx.execute(
            "INSERT INTO ZSTUDY (Z_PK, Z_ENT, ZSTATETEXT, ZDATE, ZDATEADDED, ZMODALITY, ZNAME,
             ZPATIENTID, ZSTUDYNAME, ZSTUDYINSTANCEUID)
             VALUES (?1, 5, 0, ?2, ?3, 'CT', ?4, ?5, ?6, ?7)",
            params![
                key,
                time,
                time + 7200.0,
                format!("Example^{name}"),
                format!("EX-{study}"),
                name,
                format!("2.25.301794261948172.{study}")
            ],
        )?;
        for series in 1..=2 {
            let row = key * 10 + i64::from(series);
            tx.execute(
                "INSERT INTO ZSERIES (Z_PK, Z_ENT, ZID, ZSTUDY, ZMODALITY, ZNAME)
                 VALUES (?1, 4, ?2, ?3, 'CT', 'Volume')",
                params![row, series, key],
            )?;
            for i in 1..=8 {
                number += 1;
                let mut c = Canvas::new(64, 64, 0.0);
                c.square(8, 8, 48, 100.0);
                c.text(&i.to_string(), 32, 32, 4, 300.0);
                let slice = Dicom::new(study, series, i, CT_CLASS, "CT", "Volume")
                    .patient(
                        &format!("Example^{name}"),
                        &format!("EX-{study}"),
                        "19650101",
                        "O",
                    )
                    .study(&date, name)
                    .plane(
                        [-63.0, -63.0, f64::from(i) * 2.0],
                        "1\\0\\0\\0\\1\\0",
                        [2.0, 2.0],
                        2.0,
                    )
                    .signed(&c, 0.0, 1.0);
                if number != 81 {
                    let file = format!("DATABASE.noindex/10000/{number}.dcm");
                    images.write(&file, slice.bytes(EXPLICIT))?;
                }
                let uid = format!("2.25.301794261948172.{study}.{series}.{i}");
                tx.execute(
                    "INSERT INTO ZIMAGE (Z_PK, Z_ENT, ZFRAMEID, ZSERIES, ZPATHNUMBER,
                     ZSTOREDINDATABASEFOLDER, ZSTOREDEXTENSION, ZSTOREDISKEYIMAGE,
                     ZCOMPRESSEDSOPINSTANCEUID) VALUES (?1, 2, 0, ?2, ?1, 1, 'dcm', ?3, ?4)",
                    params![number, row, i == 4, packed(&uid)],
                )?;
            }
        }
    }
    for (i, (n, image, archive)) in ROIS.into_iter().enumerate() {
        let study = 9000 + n as u32;
        let (key, name) = (n as i64 + 1, NAMES[n]);
        let root = format!("2.25.301794261948172.{study}");
        let file = Dicom::new(study, 5002, i as u32 + 1, SR_CLASS, "SR", "OsiriX ROI SR")
            .patient(
                &format!("Example^{name}"),
                &format!("EX-{study}"),
                "19650101",
                "O",
            )
            .study(&format!("2026070{key}"), name);
        let file = horos_rois(file, CT_CLASS, &format!("{root}.1.{image}"), archive);
        number += 1;
        let path = format!("DATABASE.noindex/10000/{number}.dcm");
        images.write(&path, file.bytes(EXPLICIT))?;
        let row = key * 10 + 5;
        tx.execute(
            "INSERT OR IGNORE INTO ZSERIES (Z_PK, Z_ENT, ZID, ZSTUDY, ZMODALITY, ZNAME)
             VALUES (?1, 4, 5002, ?2, 'SR', 'OsiriX ROI SR')",
            params![row, key],
        )?;
        tx.execute(
            "INSERT INTO ZIMAGE (Z_PK, Z_ENT, ZFRAMEID, ZSERIES, ZPATHNUMBER,
             ZSTOREDINDATABASEFOLDER, ZSTOREDEXTENSION, ZCOMMENT, ZCOMPRESSEDSOPINSTANCEUID)
             VALUES (?1, 2, 0, ?2, ?1, 1, 'dcm', ?3, ?4)",
            params![
                number,
                row,
                format!("{root}.1.{image}-0"),
                packed(&format!("{root}.5002.{}", i + 1))
            ],
        )?;
    }
    tx.execute_batch(
        "UPDATE ZSTUDY SET ZCOMMENT = 'Compare with the next one', ZSTATETEXT = 2,
            ZDATEOPENED = 805000000 WHERE Z_PK = 2;
         UPDATE ZSTUDY SET ZCOMMENT2 = 'Second comment in Horos', ZCOMMENT3 = 'Third comment',
            ZREPORTURL = 'REPORTS/Report Two.rtf' WHERE Z_PK = 2;
         UPDATE ZSTUDY SET ZLOCKEDSTUDY = 1, ZSTATETEXT = 4 WHERE Z_PK = 3;
         UPDATE ZSERIES SET ZCOMMENT = 'Good series' WHERE Z_PK = 31;
         INSERT INTO ZALBUM (Z_PK, ZINDEX, ZSMARTALBUM, ZNAME, ZPREDICATESTRING) VALUES
            (1, 1, 0, 'Teaching', NULL),
            (2, 2, 1, 'Reviewed', 'stateText == 2'),
            (3, 3, 1, 'Just Added', '(dateAdded >= $NSDATE_LASTHOUR)'),
            (4, 4, 1, 'Today', '(date >= $NSDATE_TODAY)');
         INSERT INTO Z_1STUDIES VALUES (1, 2), (1, 3), (1, 5);",
    )?;
    tx.commit()?;
    Ok(images.count + 1)
}
