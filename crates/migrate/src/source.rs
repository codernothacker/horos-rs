//! Reads the tables of Core Data into memory.
//!
//! Tables and columns are found by name: their order and the entity numbers in the names
//! of the join tables differ between versions of the model. A column that is missing is
//! read as empty.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::config::DbConfig;
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode, OpenFlags, Row};

use crate::error::{Error, Result};
use crate::folder::{Folder, Lookup};
use crate::report::{Issue, IssueKind, Issues};
use crate::store::{DatabaseFile, State, TempFolder};

/// Bytes of one text. Comments of Horos are a few lines.
const MAX_TEXT: usize = 1 << 20;
const MAX_ROWS: usize = 10_000_000;
/// Bytes of one row. Rows hold thumbnails and window states.
const MAX_ROW_BYTES: i32 = 1 << 28;

#[derive(Clone, Debug, Default)]
pub struct OpenOptions {
    /// The user has confirmed that Horos is not running, or that the folder is a copy.
    /// Needed when there are signs that the database is in use.
    pub horos_is_closed: bool,
    /// The folder that holds `DATABASE.noindex`, when it is not beside the database. See
    /// [`IssueKind::DataElsewhere`].
    pub data_folder: Option<PathBuf>,
}

/// Seconds since 2001-01-01 UTC.
pub(crate) type HorosTime = f64;

pub(crate) const TEXTS: usize = StudyText::ALL.len();

/// The text columns of a study. Smart albums name them as [`Self::key`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StudyText {
    Uid,
    Name,
    PatientId,
    PatientUid,
    PatientSex,
    StudyName,
    Modality,
    Accession,
    Institution,
    Referring,
    Performing,
    Id,
    Comment,
    Comment2,
    Comment3,
    Comment4,
    ReportUrl,
    DictateUrl,
}

impl StudyText {
    pub const ALL: [Self; 18] = [
        Self::Uid,
        Self::Name,
        Self::PatientId,
        Self::PatientUid,
        Self::PatientSex,
        Self::StudyName,
        Self::Modality,
        Self::Accession,
        Self::Institution,
        Self::Referring,
        Self::Performing,
        Self::Id,
        Self::Comment,
        Self::Comment2,
        Self::Comment3,
        Self::Comment4,
        Self::ReportUrl,
        Self::DictateUrl,
    ];

    /// The attribute in the model of Horos.
    pub fn key(self) -> &'static str {
        match self {
            Self::Uid => "studyInstanceUID",
            Self::Name => "name",
            Self::PatientId => "patientID",
            Self::PatientUid => "patientUID",
            Self::PatientSex => "patientSex",
            Self::StudyName => "studyName",
            Self::Modality => "modality",
            Self::Accession => "accessionNumber",
            Self::Institution => "institutionName",
            Self::Referring => "referringPhysician",
            Self::Performing => "performingPhysician",
            Self::Id => "id",
            Self::Comment => "comment",
            Self::Comment2 => "comment2",
            Self::Comment3 => "comment3",
            Self::Comment4 => "comment4",
            Self::ReportUrl => "reportURL",
            Self::DictateUrl => "dictateURL",
        }
    }
}

#[derive(Default)]
pub(crate) struct Study {
    pub(crate) texts: [Option<String>; TEXTS],
    pub date: Option<HorosTime>,
    pub date_added: Option<HorosTime>,
    pub date_opened: Option<HorosTime>,
    pub date_of_birth: Option<HorosTime>,
    pub state: Option<i64>,
    pub locked: Option<i64>,
    pub has_window_state: bool,
    pub series: Vec<usize>,
}

impl Study {
    pub fn text(&self, which: StudyText) -> Option<&str> {
        self.texts[which as usize].as_deref()
    }

    #[cfg(test)]
    pub fn with(mut self, which: StudyText, value: &str) -> Self {
        self.texts[which as usize] = Some(value.to_owned());
        self
    }
}

#[derive(Default)]
pub(crate) struct Series {
    pub study: Option<usize>,
    pub id: Option<i64>,
    pub name: Option<String>,
    pub modality: Option<String>,
    pub description: Option<String>,
    pub comment: Option<String>,
    /// Comments 2 to 4, also empty ones.
    pub more_comments: Vec<String>,
    pub state: Option<i64>,
    pub has_view: bool,
    pub images: Vec<usize>,
}

impl Series {
    /// Horos looks for ROIs in series with this name and number.
    pub fn holds_rois(&self) -> bool {
        // Scanners use such numbers for images too.
        let is_report = self.modality.as_deref() == Some("SR");
        self.name.as_deref() == Some("OsiriX ROI SR") || (self.id == Some(5002) && is_report)
    }

    /// Files that Horos makes to keep its own data in.
    pub fn is_internal(&self) -> bool {
        const NAMES: [&str; 4] = [
            "OsiriX ROI SR",
            "OsiriX Annotations SR",
            "OsiriX Report SR",
            "OsiriX WindowsState SR",
        ];
        self.name.as_deref().is_some_and(|n| NAMES.contains(&n))
    }
}

/// Where a file is, as the database says.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Place {
    /// `<number>.dcm` in the folders of `DATABASE.noindex`.
    Number(u32),
    /// Any other name in there, or a full path.
    Path(Box<str>),
    /// Nothing usable.
    None,
}

pub(crate) struct Image {
    pub series: Option<usize>,
    /// Empty when unknown.
    pub sop_uid: Box<str>,
    pub frame: u32,
    pub key: bool,
    pub place: Place,
    pub comments: u32,
    pub has_state: bool,
}

pub(crate) struct Album {
    pub name: String,
    pub smart: bool,
    pub predicate: String,
    pub index: i64,
    pub studies: Vec<usize>,
}

#[derive(Default)]
pub(crate) struct Tables {
    pub studies: Vec<Study>,
    pub series: Vec<Series>,
    pub images: Vec<Image>,
    /// As Horos lists them.
    pub albums: Vec<Album>,
    pub log_entries: u64,
}

/// A database of Horos that has been read. Nothing of it stays open.
pub struct Source {
    pub(crate) tables: Tables,
    /// Of `Database.sql`.
    pub(crate) base: PathBuf,
    pub(crate) data: PathBuf,
    pub(crate) issues: Issues,
    pub(crate) database: DatabaseFile,
    pub(crate) state: State,
    version: Option<String>,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("studies", &self.tables.studies.len())
            .field("images", &self.tables.images.len())
            .finish_non_exhaustive()
    }
}

impl Source {
    /// Reads the database in this folder, or in the `Horos Data` in it.
    ///
    /// `work` is a folder of the caller for the temporary copy: [`crate::records_dir`]. Do
    /// not share it with another process. Blocks for as long as it takes to copy the
    /// database, but does not look at the images.
    pub fn open(folder: &Path, work: &Path, options: &OpenOptions) -> Result<Self> {
        let (folder, path) = find_database(folder)?;
        let base = folder.root().to_owned();
        refuse_nested(&base, work)?;
        let database = DatabaseFile(path);
        let signs = database.signs_of_use();
        if !signs.is_empty() && !options.horos_is_closed {
            return Err(Error::MayBeInUse(signs));
        }
        let mut issues = Issues::default();
        let (tables, state) = {
            let temp = TempFolder::new(work).map_err(Error::io("make a temporary folder"))?;
            let (copy, state) = database.copy_to(temp.path())?;
            (read_tables(&copy, &mut issues)?, state)
        };
        let small_file = |name| match folder.find(&[name]) {
            Lookup::File { path, size } if size < 4096 => std::fs::read_to_string(path).ok(),
            _ => None,
        };
        let data = match &options.data_folder {
            Some(data) => data.clone(),
            None => {
                // The path is of the Mac. Only the user knows where that is now.
                let elsewhere = small_file("DBFOLDER_LOCATION").filter(|p| !p.trim().is_empty());
                if let Some(path) = elsewhere {
                    let mut issue = Issue::new(IssueKind::DataElsewhere);
                    issue.text = Some(path.trim().to_owned());
                    issues.add(issue);
                }
                base.clone()
            }
        };
        let data = data
            .canonicalize()
            .map_err(Error::io("open the folder with the images"))?;
        refuse_nested(&data, work)?;
        Ok(Self {
            tables,
            version: small_file("DB_VERSION").map(|v| v.trim().to_owned()),
            base,
            data,
            issues,
            database,
            state,
        })
    }

    /// The folder with `Database.sql`.
    pub fn folder(&self) -> &Path {
        &self.base
    }

    /// Horos 4.0.1 writes `2.5`.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Whether the database still has the same bytes as when it was read.
    pub fn is_unchanged(&self) -> bool {
        self.database.state().is_ok_and(|now| now == self.state)
    }
}

/// `ours` may not exist yet.
pub(crate) fn refuse_nested(source: &Path, ours: &Path) -> Result<()> {
    let ours = std::path::absolute(ours).map_err(Error::io("find a folder"))?;
    let real = ours.ancestors().find_map(|a| a.canonicalize().ok());
    match real {
        Some(real) if real.starts_with(source) => Err(Error::Nested),
        _ => Ok(()),
    }
}

fn find_database(folder: &Path) -> Result<(Folder, PathBuf)> {
    let open = |path: &Path| Folder::new(path).map_err(Error::io("open the folder"));
    let folder = open(folder)?;
    let inner = match folder.find(&["Horos Data"]) {
        Lookup::Dir(path) => Some(open(&path)?),
        _ => None,
    };
    for folder in std::iter::once(folder).chain(inner) {
        match folder.find(&[DatabaseFile::file_name()]) {
            Lookup::File { path, .. } => return Ok((folder, path)),
            Lookup::Unreadable(kind) => {
                return Err(Error::io("read the database")(kind.into()));
            }
            _ => {}
        }
    }
    Err(Error::NotHoros)
}

fn database_error(e: rusqlite::Error) -> Error {
    match e.sqlite_error_code() {
        Some(ErrorCode::DiskFull) => Error::DiskFull,
        _ => Error::Damaged,
    }
}

fn read_tables(copy: &Path, issues: &mut Issues) -> Result<Tables> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(copy, flags).map_err(database_error)?;
    let prepare = || -> rusqlite::Result<String> {
        // The schema may be hostile.
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_ROW_BYTES)?;
        // Takes in what is in a journal or `-wal`.
        db.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
        db.pragma_update(None, "query_only", true)?;
        db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
    };
    if prepare().map_err(database_error)? != "ok" {
        issues.add(Issue::new(IssueKind::DatabaseDamaged));
    }
    Reader { db: &db, issues }.all()
}

/// Quoted, since it comes from the database.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The values of one row, checked. What cannot be used is `None` and counted.
struct Fields<'a> {
    row: &'a Row<'a>,
    damaged: &'a mut u64,
}

impl Fields<'_> {
    fn value(&mut self, column: usize) -> ValueRef<'_> {
        self.row.get_ref(column).unwrap_or(ValueRef::Null)
    }

    /// Empty texts are kept: Horos tells them from missing ones.
    fn text(&mut self, column: usize) -> Option<String> {
        let text = match self.value(column) {
            ValueRef::Null => return None,
            ValueRef::Text(t) if t.len() <= MAX_TEXT => std::str::from_utf8(t).ok(),
            ValueRef::Integer(i) => return Some(i.to_string()),
            _ => None,
        };
        let text = text.map(|t| t.replace('\0', ""));
        if text.is_none() {
            *self.damaged += 1;
        }
        text
    }

    fn number(&mut self, column: usize) -> Option<i64> {
        let number = match self.value(column) {
            ValueRef::Null => return None,
            ValueRef::Integer(i) => Some(i),
            ValueRef::Real(f) if f.fract() == 0.0 && f.abs() < 1e15 => Some(f as i64),
            _ => None,
        };
        if number.is_none() {
            *self.damaged += 1;
        }
        number
    }

    fn time(&mut self, column: usize) -> Option<HorosTime> {
        let time = match self.value(column) {
            ValueRef::Null => return None,
            ValueRef::Integer(i) => Some(i as f64),
            ValueRef::Real(f) if f.is_finite() => Some(f),
            _ => None,
        };
        if time.is_none() {
            *self.damaged += 1;
        }
        time
    }

    fn flag(&mut self, column: usize) -> bool {
        self.number(column).is_some_and(|n| n != 0)
    }

    fn is_set(&mut self, column: usize) -> bool {
        !matches!(self.value(column), ValueRef::Null)
    }
}

/// Two digits in each byte, see `sopInstanceUIDEncode` in `DicomImage.m`.
fn unpack_uid(packed: &[u8]) -> Option<String> {
    if packed.len() > 64 {
        return None;
    }
    let mut uid = String::new();
    for half in packed.iter().flat_map(|b| [b >> 4, b & 15]) {
        match half {
            0 => break,
            1..=10 => uid.push((b'0' + half - 1) as char),
            11 => uid.push('.'),
            _ => return None,
        }
    }
    Some(uid)
}

fn place(number: Option<i64>, path: Option<String>) -> Place {
    match (number, path) {
        (Some(n), _) => u32::try_from(n)
            .ok()
            .filter(|n| i32::try_from(*n).is_ok())
            .map_or(Place::None, Place::Number),
        (None, Some(path)) if !path.is_empty() => Place::Path(path.into()),
        _ => Place::None,
    }
}

struct Reader<'a> {
    db: &'a Connection,
    issues: &'a mut Issues,
}

impl Reader<'_> {
    fn columns(&self, table: &str) -> Result<Vec<String>> {
        let sql = format!("PRAGMA table_info({})", quoted(table));
        let mut query = self.db.prepare(&sql).map_err(database_error)?;
        let names = query.query_map([], |r| r.get(1)).map_err(database_error)?;
        names
            .collect::<rusqlite::Result<_>>()
            .map_err(database_error)
    }

    /// Calls `each` with the primary key and the fields of every row. Damage ends the table
    /// and is noted.
    fn rows(
        &mut self,
        table: &str,
        known: &[String],
        wanted: &[&str],
        mut each: impl FnMut(i64, Fields),
    ) -> Result<()> {
        let column = |name: &&str| match known.iter().find(|k| k.eq_ignore_ascii_case(name)) {
            Some(name) => quoted(name),
            None => "NULL".to_owned(),
        };
        let columns: Vec<String> = wanted.iter().map(column).collect();
        let sql = format!("SELECT {} FROM {}", columns.join(", "), quoted(table));
        let mut query = self.db.prepare(&sql).map_err(database_error)?;
        let mut rows = query.query([]).map_err(database_error)?;
        let (mut count, mut damaged) = (0, 0);
        let complete = loop {
            match rows.next() {
                Ok(None) => break true,
                Ok(Some(_)) if count == MAX_ROWS => break false,
                Ok(Some(row)) => {
                    let mut fields = Fields {
                        row,
                        damaged: &mut damaged,
                    };
                    match fields.number(0) {
                        Some(key) => each(key, fields),
                        None => damaged += 1,
                    }
                    count += 1;
                }
                Err(_) => break false,
            }
        };
        if !complete {
            self.issues.add(Issue::new(IssueKind::DatabaseDamaged));
        }
        if damaged > 0 {
            self.issues.add_many(IssueKind::FieldDamaged, damaged);
        }
        Ok(())
    }

    fn all(&mut self) -> Result<Tables> {
        let mut query = self
            .db
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' LIMIT 10000")
            .map_err(database_error)?;
        let names = query.query_map([], |r| r.get(0)).map_err(database_error)?;
        let names: Vec<String> = names
            .collect::<rusqlite::Result<_>>()
            .map_err(database_error)?;
        let has = |name: &str| names.iter().any(|n| n == name);
        for table in ["ZSTUDY", "ZSERIES", "ZIMAGE"] {
            if !has(table) {
                return Err(Error::UnknownModel(table));
            }
        }
        let mut tables = Tables::default();
        let study_of = self.studies(&mut tables)?;
        let series_of = self.series(&mut tables, &study_of)?;
        self.images(&mut tables, &series_of)?;
        if has("ZALBUM") {
            self.albums(&mut tables, &names, &study_of)?;
        }
        if has("ZLOGENTRY") {
            let count = "SELECT count(*) FROM ZLOGENTRY";
            let count = self.db.query_row(count, [], |r| r.get::<_, i64>(0));
            tables.log_entries = count.unwrap_or(0).max(0) as u64;
        }
        Ok(tables)
    }

    fn studies(&mut self, tables: &mut Tables) -> Result<HashMap<i64, usize>> {
        let known = self.columns("ZSTUDY")?;
        let texts: Vec<String> = StudyText::ALL
            .iter()
            .map(|t| format!("Z{}", t.key().to_uppercase()))
            .collect();
        let mut wanted = vec![
            "Z_PK",
            "ZDATE",
            "ZDATEADDED",
            "ZDATEOPENED",
            "ZDATEOFBIRTH",
            "ZSTATETEXT",
            "ZLOCKEDSTUDY",
            "ZWINDOWSSTATE",
        ];
        let first = wanted.len();
        wanted.extend(texts.iter().map(String::as_str));
        let mut index = HashMap::new();
        self.rows("ZSTUDY", &known, &wanted, |key, mut f| {
            index.insert(key, tables.studies.len());
            tables.studies.push(Study {
                date: f.time(1),
                date_added: f.time(2),
                date_opened: f.time(3),
                date_of_birth: f.time(4),
                state: f.number(5),
                locked: f.number(6),
                has_window_state: f.is_set(7),
                texts: std::array::from_fn(|i| f.text(first + i)),
                series: Vec::new(),
            });
        })?;
        Ok(index)
    }

    fn series(
        &mut self,
        tables: &mut Tables,
        study_of: &HashMap<i64, usize>,
    ) -> Result<HashMap<i64, usize>> {
        let known = self.columns("ZSERIES")?;
        let wanted = [
            "Z_PK",
            "ZSTUDY",
            "ZID",
            "ZNAME",
            "ZMODALITY",
            "ZSERIESDESCRIPTION",
            "ZCOMMENT",
            "ZCOMMENT2",
            "ZCOMMENT3",
            "ZCOMMENT4",
            "ZSTATETEXT",
            "ZWINDOWWIDTH",
        ];
        let mut index = HashMap::new();
        let mut lost = 0;
        self.rows("ZSERIES", &known, &wanted, |key, mut f| {
            let study = f.number(1).and_then(|s| study_of.get(&s)).copied();
            index.insert(key, tables.series.len());
            match study {
                Some(study) => tables.studies[study].series.push(tables.series.len()),
                None => lost += 1,
            }
            tables.series.push(Series {
                study,
                id: f.number(2),
                name: f.text(3),
                modality: f.text(4),
                description: f.text(5),
                comment: f.text(6),
                more_comments: (7..10).map(|c| f.text(c).unwrap_or_default()).collect(),
                state: f.number(10),
                has_view: f.is_set(11),
                images: Vec::new(),
            });
        })?;
        self.issues.add_many(IssueKind::WithoutParent, lost);
        Ok(index)
    }

    fn images(&mut self, tables: &mut Tables, series_of: &HashMap<i64, usize>) -> Result<()> {
        let known = self.columns("ZIMAGE")?;
        let has = |name: &str| known.iter().any(|k| k == name);
        if !has("ZPATHNUMBER") && !has("ZPATHSTRING") {
            return Err(Error::UnknownModel("path of the images"));
        }
        let wanted = [
            "Z_PK",
            "ZSERIES",
            "ZFRAMEID",
            "ZSTOREDISKEYIMAGE",
            "ZPATHNUMBER",
            "ZPATHSTRING",
            "ZCOMPRESSEDSOPINSTANCEUID",
            "ZSTATETEXT",
            "ZCOMMENT",
            "ZCOMMENT2",
            "ZCOMMENT3",
            "ZCOMMENT4",
        ];
        let mut lost = 0;
        self.rows("ZIMAGE", &known, &wanted, |_, mut f| {
            let series = f.number(1).and_then(|s| series_of.get(&s)).copied();
            match series {
                Some(series) => tables.series[series].images.push(tables.images.len()),
                None => lost += 1,
            }
            let sop_uid = match f.value(6) {
                ValueRef::Blob(b) => unpack_uid(b),
                ValueRef::Null => Some(String::new()),
                _ => None,
            };
            if sop_uid.is_none() {
                *f.damaged += 1;
            }
            let texts = |f: &mut Fields| (8..12).filter_map(|c| f.text(c)).collect::<Vec<_>>();
            tables.images.push(Image {
                series,
                sop_uid: sop_uid.unwrap_or_default().into(),
                frame: f.number(2).and_then(|n| n.try_into().ok()).unwrap_or(0),
                key: f.flag(3),
                place: place(f.number(4), f.text(5)),
                has_state: f.text(7).is_some_and(|s| !s.is_empty() && s != "0"),
                comments: texts(&mut f).iter().filter(|t| !t.is_empty()).count() as u32,
            });
        })?;
        self.issues.add_many(IssueKind::WithoutParent, lost);
        Ok(())
    }

    fn albums(
        &mut self,
        tables: &mut Tables,
        names: &[String],
        study_of: &HashMap<i64, usize>,
    ) -> Result<()> {
        let known = self.columns("ZALBUM")?;
        let wanted = ["Z_PK", "ZNAME", "ZSMARTALBUM", "ZPREDICATESTRING", "ZINDEX"];
        let mut albums = Vec::<(i64, Album)>::new();
        self.rows("ZALBUM", &known, &wanted, |key, mut f| {
            let album = Album {
                name: f.text(1).unwrap_or_default(),
                smart: f.flag(2),
                predicate: f.text(3).unwrap_or_default(),
                index: f.number(4).unwrap_or(0),
                studies: Vec::new(),
            };
            albums.push((key, album));
        })?;
        let places: HashMap<i64, usize> = albums.iter().zip(0..).map(|(a, i)| (a.0, i)).collect();
        // Named after either side of the relation, such as `Z_1STUDIES`.
        for table in names
            .iter()
            .filter(|n| numbered(n, "STUDIES") || numbered(n, "ALBUMS"))
        {
            let known = self.columns(table)?;
            let side = |end| known.iter().find(|c| numbered(c, end)).map(String::as_str);
            let (Some(album), Some(study)) = (side("ALBUMS"), side("STUDIES")) else {
                continue;
            };
            let mut lost = 0;
            self.rows(table, &known, &[album, study], |album, mut f| {
                let study = f.number(1).and_then(|s| study_of.get(&s));
                match (places.get(&album), study) {
                    (Some(album), Some(study)) => albums[*album].1.studies.push(*study),
                    _ => lost += 1,
                }
            })?;
            self.issues.add_many(IssueKind::WithoutParent, lost);
        }
        // Albums that were never moved all have the same index.
        albums.sort_by(|a, b| (a.1.index, &a.1.name, a.0).cmp(&(b.1.index, &b.1.name, b.0)));
        tables.albums = albums.into_iter().map(|a| a.1).collect();
        for album in &mut tables.albums {
            album.studies.sort_unstable();
            album.studies.dedup();
        }
        Ok(())
    }
}

/// `Z_<entity><end>`, perhaps with a number behind it.
fn numbered(name: &str, end: &str) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let rest = name.strip_prefix("Z_").and_then(|n| n.split_once(end));
    rest.is_some_and(|(entity, more)| !entity.is_empty() && digits(entity) && digits(more))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_uids() {
        // From the source: 0 ends, 1 to 10 are digits, 11 is a dot.
        let packed = [0x2B, 0x3B, 0x91, 0xA0];
        assert_eq!(unpack_uid(&packed).as_deref(), Some("1.2.809"));
        assert_eq!(unpack_uid(&[0x2B, 0x20]).as_deref(), Some("1.1"));
        assert_eq!(unpack_uid(&[0xCC]), None);
        assert_eq!(unpack_uid(&[0x11; 65]), None);
        assert_eq!(unpack_uid(&[]).as_deref(), Some(""));
    }

    #[test]
    fn names_of_join_tables() {
        assert!(numbered("Z_1STUDIES", "STUDIES"));
        assert!(numbered("Z_12STUDIES1", "STUDIES"));
        for other in ["ZSTUDIES", "Z_STUDIES", "Z_1ALBUMS", "Z_1STUDIESX"] {
            assert!(!numbered(other, "STUDIES"));
        }
    }

    #[test]
    fn places() {
        assert_eq!(place(Some(7), Some("x".into())), Place::Number(7));
        assert_eq!(place(Some(-7), None), Place::None);
        assert_eq!(place(Some(1 << 40), None), Place::None);
        assert_eq!(
            place(None, Some("9.hdr".into())),
            Place::Path("9.hdr".into())
        );
        assert_eq!(place(None, Some(String::new())), Place::None);
    }
}
