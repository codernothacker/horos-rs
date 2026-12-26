//! Tables and migrations.
//!
//! `pending` is the journal that keeps files and rows consistent. The id that
//! names a file is written there before the file is made, and before its row is
//! deleted or takes another file. Whoever finds an id in it removes the file,
//! unless an image or conflict row uses it. So a file without a row, or a row
//! without a file, cannot survive the next start.

use rusqlite::{Connection, TransactionBehavior};

use crate::error::{Error, Result};

/// Each entry moves the schema up by one version. Never change an entry that
/// was released; add another.
pub(crate) const MIGRATIONS: &[&str] = &[
    "
CREATE TABLE patient (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    patient_id TEXT NOT NULL,
    birth_date TEXT NOT NULL,
    sex TEXT NOT NULL,
    name_fold TEXT NOT NULL,
    id_fold TEXT NOT NULL
) STRICT;
CREATE TABLE study (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    patient INTEGER NOT NULL REFERENCES patient(id),
    -- The Study Instance UID, or a stand-in.
    key TEXT NOT NULL,
    uid TEXT,
    date TEXT NOT NULL,
    time TEXT NOT NULL,
    description TEXT NOT NULL,
    description_fold TEXT NOT NULL,
    accession TEXT NOT NULL,
    accession_fold TEXT NOT NULL,
    referring TEXT NOT NULL,
    institution TEXT NOT NULL,
    -- As \\CT\\PT\\
    modalities TEXT NOT NULL DEFAULT '',
    date_added INTEGER NOT NULL,
    date_opened INTEGER,
    status INTEGER NOT NULL DEFAULT 0,
    comment TEXT NOT NULL DEFAULT '',
    comment_fold TEXT NOT NULL DEFAULT '',
    locked INTEGER NOT NULL DEFAULT 0,
    UNIQUE (key, patient)
) STRICT;
CREATE INDEX study_patient ON study(patient);
CREATE INDEX study_date ON study(date);
-- Display series, see grouping.rs.
CREATE TABLE series (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    study INTEGER NOT NULL REFERENCES study(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    part INTEGER NOT NULL,
    label TEXT NOT NULL,
    modality TEXT NOT NULL,
    number INTEGER,
    description TEXT NOT NULL,
    protocol TEXT NOT NULL,
    date TEXT NOT NULL,
    time TEXT NOT NULL,
    comment TEXT NOT NULL DEFAULT '',
    UNIQUE (study, key, part)
) STRICT;
CREATE TABLE image (
    -- Taken from pending, and the name of the file.
    id INTEGER PRIMARY KEY,
    study INTEGER NOT NULL REFERENCES study(id) ON DELETE CASCADE,
    series INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    sop_uid TEXT NOT NULL,
    sop_class_uid TEXT NOT NULL,
    series_uid TEXT,
    series_number INTEGER,
    instance_number INTEGER,
    transfer_syntax TEXT NOT NULL,
    frames INTEGER NOT NULL,
    rows INTEGER NOT NULL,
    columns INTEGER NOT NULL,
    size INTEGER NOT NULL,
    -- Only for files indexed in place.
    path TEXT,
    -- Origin, row direction, column direction, column and row spacing of the
    -- first frame: 11 little-endian doubles.
    plane BLOB,
    -- Display order of the frames, little-endian u32, when not as stored.
    frame_order BLOB,
    UNIQUE (study, sop_uid)
) STRICT;
CREATE INDEX image_series ON image(series);
CREATE INDEX image_sop_uid ON image(sop_uid);
CREATE TABLE key_image (
    image INTEGER NOT NULL REFERENCES image(id) ON DELETE CASCADE,
    frame INTEGER NOT NULL,
    PRIMARY KEY (image, frame)
) STRICT, WITHOUT ROWID;
CREATE TABLE album (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    -- StudyFilter as JSON for smart albums.
    filter TEXT
) STRICT;
CREATE TABLE album_study (
    album INTEGER NOT NULL REFERENCES album(id) ON DELETE CASCADE,
    study INTEGER NOT NULL REFERENCES study(id) ON DELETE CASCADE,
    PRIMARY KEY (album, study)
) STRICT, WITHOUT ROWID;
CREATE INDEX album_study_study ON album_study(study);
CREATE TABLE pending (id INTEGER PRIMARY KEY AUTOINCREMENT) STRICT;
CREATE TABLE quarantine (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    original_name TEXT NOT NULL,
    reason TEXT NOT NULL,
    date INTEGER NOT NULL
) STRICT;
",
    "
-- The file and its thumbnails, when it is not named by id. Taken from pending.
ALTER TABLE image ADD COLUMN file INTEGER;
-- See content.rs. NULL when not known: older rows, and files indexed in place.
ALTER TABLE image ADD COLUMN hash BLOB;
-- Modification time in microseconds, only for files indexed in place.
ALTER TABLE image ADD COLUMN modified INTEGER;
CREATE UNIQUE INDEX image_file ON image(file) WHERE file IS NOT NULL;
CREATE TABLE conflict (
    -- Taken from pending, and the name of the file.
    id INTEGER PRIMARY KEY,
    image INTEGER NOT NULL REFERENCES image(id) ON DELETE CASCADE,
    -- Only for files indexed in place.
    path TEXT,
    original_name TEXT NOT NULL,
    origin INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    date INTEGER NOT NULL,
    size INTEGER NOT NULL,
    hash BLOB NOT NULL,
    UNIQUE (image, hash)
) STRICT;
",
    "
-- One row: how often the database was changed, see health.rs.
CREATE TABLE state (changes INTEGER NOT NULL) STRICT;
INSERT INTO state VALUES (1);
",
    "
-- When another program had added the study, before it came here. `date_added` stays the
-- time when it arrived here, which protects it from being cleaned up.
ALTER TABLE study ADD COLUMN original_added INTEGER;
-- What another program knew about a study and has no other place here. Never searched.
CREATE TABLE study_note (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    study INTEGER NOT NULL REFERENCES study(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    text TEXT NOT NULL,
    UNIQUE (study, title, text)
) STRICT;
-- Files that belong to a study, but are not DICOM.
CREATE TABLE attachment (
    -- Taken from pending, and the name of the file.
    id INTEGER PRIMARY KEY,
    study INTEGER NOT NULL REFERENCES study(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    hash BLOB NOT NULL,
    date INTEGER NOT NULL,
    UNIQUE (study, hash, size)
) STRICT;
-- However the study is deleted, the file goes with it.
CREATE TRIGGER attachment_deleted AFTER DELETE ON attachment BEGIN
    INSERT OR IGNORE INTO pending (id) VALUES (old.id);
END;
",
    "
-- NULL when nobody has looked into the files yet, see `Library::complete`.
ALTER TABLE study ADD COLUMN performing TEXT;
ALTER TABLE study ADD COLUMN study_id TEXT;
",
    "
-- Points, lengths and angles that were made in planes through a volume: in the patient, and
-- not on an image. See measure.rs.
CREATE TABLE space_measure (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    uid TEXT NOT NULL UNIQUE,
    study INTEGER NOT NULL REFERENCES study(id) ON DELETE CASCADE,
    space TEXT NOT NULL,
    -- One to three points of three little-endian doubles, mm.
    points BLOB NOT NULL,
    slab REAL NOT NULL,
    phase INTEGER,
    date INTEGER NOT NULL
) STRICT;
CREATE INDEX space_measure_study ON space_measure(study);
",
    "
-- Studies that are shown as one, see merge.rs. The study that this one was merged into, the
-- one that both are shown in, and when.
ALTER TABLE study ADD COLUMN merged_into INTEGER;
ALTER TABLE study ADD COLUMN merged_root INTEGER;
ALTER TABLE study ADD COLUMN merged_at INTEGER;
CREATE INDEX study_merged_into ON study(merged_into) WHERE merged_into IS NOT NULL;
CREATE INDEX study_merged_root ON study(merged_root) WHERE merged_root IS NOT NULL;
",
    "
-- Patients that are one person have the same number, see person.rs.
ALTER TABLE patient ADD COLUMN person INTEGER;
CREATE INDEX patient_person ON patient(person) WHERE person IS NOT NULL;
-- Who wrote the comment: 0 nobody yet, 1 a user, 2 made of the files, see comment.rs. Nobody
-- knows whether an empty one of before was taken away by somebody, so all are of users.
ALTER TABLE study ADD COLUMN comment_by INTEGER NOT NULL DEFAULT 0;
ALTER TABLE series ADD COLUMN comment_by INTEGER NOT NULL DEFAULT 0;
UPDATE study SET comment_by = 1;
UPDATE series SET comment_by = 1;
",
];

pub(crate) fn configure(db: &Connection) -> Result<()> {
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    // Sources are deleted after a commit, so it has to be on the disk.
    db.pragma_update(None, "synchronous", "FULL")?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.set_prepared_statement_cache_capacity(64);
    Ok(())
}

pub(crate) fn check_version(found: i64) -> Result<()> {
    check(found, MIGRATIONS)
}

/// The version of a database that this one has to upgrade.
pub(crate) fn older(db: &Connection) -> Result<Option<i64>> {
    let found: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok((1..MIGRATIONS.len() as i64)
        .contains(&found)
        .then_some(found))
}

fn check(found: i64, migrations: &[&str]) -> Result<()> {
    let known = migrations.len() as i64;
    if found > known {
        return Err(Error::NewerVersion { found, known });
    }
    Ok(())
}

pub(crate) fn migrate(db: &mut Connection) -> Result<()> {
    migrate_with(db, MIGRATIONS)
}

/// With the entries that a version of the program knows.
pub(crate) fn migrate_with(db: &mut Connection, migrations: &[&str]) -> Result<()> {
    let found: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    check(found, migrations)?;
    if found == migrations.len() as i64 {
        return Ok(());
    }
    // All of them or none, so that it always is one of the versions that were released.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for sql in &migrations[found.max(0) as usize..] {
        tx.execute_batch(sql)?;
    }
    tx.pragma_update(None, "user_version", migrations.len() as i64)?;
    tx.commit()?;
    Ok(())
}
