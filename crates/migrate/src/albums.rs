//! Files with albums, as "Save Albums" of Horos writes them and "Import Albums" reads them.
//!
//! The file is a property list: an array with a dictionary for each album. An album with a
//! rule has `smartAlbum` and `predicateString`, any other one has `studies`, each with its
//! Study Instance UID and what else is known about it. Files of this program have the same
//! keys, so Horos reads them. Two are added that Horos passes over: [`FILTER`] with the rule of
//! this program, which says it exactly, and [`VERSION`].
//!
//! One key of Horos is not written: `patientUID`, which it makes of the name, the ID and the
//! date of birth as its settings say. It is used for the empty study only that Horos makes when
//! it does not have a study, and is set when the images arrive.
//!
//! Differences to Horos when a file is read: a study that the library does not have is
//! counted, where Horos makes an empty one for it, and a study that belongs to somebody else
//! here (another Patient ID with the same UID) is not added.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::Path;

use viewer_library::{
    Album, AlbumId, AlbumKind, DateRange, Library, StudyFilter, StudyId, StudyQuery, StudyRow,
};

use crate::plist::{self, Value};
use crate::predicate::{Context, NotExact, Rule, day_number};
use crate::{Error, Result};

const FILTER: &str = "horosViewerFilter";
const VERSION: &str = "horosViewerVersion";
/// A library with a million studies in albums needs less.
const LARGEST: u64 = 256 << 20;
const MOST_ALBUMS: usize = 10_000;
const LONGEST_NAME: usize = 1000;

/// What a file of Horos or of this program says.
#[derive(Clone)]
pub struct AlbumFile {
    albums: Vec<Listed>,
}

#[derive(Clone)]
struct Listed {
    name: String,
    content: Content,
}

#[derive(Clone)]
enum Content {
    Studies(Vec<Entry>),
    Smart(Box<std::result::Result<StudyFilter, NotExact>>),
}

#[derive(Clone)]
struct Entry {
    uid: String,
    patient_id: Option<String>,
}

/// What becomes of an album.
#[derive(Clone, Debug, PartialEq)]
pub enum AlbumStep {
    /// It is made, with a rule or with studies.
    New,
    /// There is one with this name. The studies are added to it.
    Joins(AlbumId),
    /// There is one with this name and nothing to add. As in Horos, a rule that is there stays.
    Kept,
    /// The rule cannot be taken over.
    NotReadable(NotExact),
}

/// An album of a file, compared with the library.
#[derive(Clone)]
pub struct AlbumComing {
    pub name: String,
    pub smart: bool,
    pub step: AlbumStep,
    filter: Option<StudyFilter>,
    /// To be added.
    pub studies: Vec<StudyId>,
    /// In the album already.
    pub there: usize,
    /// Not in the library.
    pub missing: usize,
    /// In the library under the name of another patient.
    pub other_patient: usize,
}

impl AlbumComing {
    /// Whether adding it does anything.
    pub fn changes(&self) -> bool {
        match self.step {
            AlbumStep::New => true,
            AlbumStep::Joins(_) => !self.studies.is_empty(),
            AlbumStep::Kept | AlbumStep::NotReadable(_) => false,
        }
    }
}

/// What was written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AlbumsSaved {
    pub albums: usize,
    pub studies: usize,
    /// Studies without a Study Instance UID, which nobody could find again.
    pub without_uid: usize,
    /// Rules that Horos has no words for. It shows an empty album for them.
    pub not_for_horos: usize,
}

/// `offsets` are the differences between local time and UTC in seconds, for rules with fixed
/// dates. A file does not say in which time zone it was written, so this computer's are used.
pub fn read_albums(path: &Path, library: &Library, offsets: Vec<i64>) -> Result<AlbumFile> {
    let failed = |e| Error::io("read the file")(e);
    let file = std::fs::File::open(path).map_err(failed)?;
    if file.metadata().map_err(failed)?.len() > LARGEST {
        return Err(Error::NotAlbums);
    }
    let mut bytes = Vec::new();
    file.take(LARGEST).read_to_end(&mut bytes).map_err(failed)?;
    let context = Context {
        offsets,
        modalities: library.modalities()?.into_iter().collect(),
        hours: true,
    };
    let list = plist::read(&bytes).and_then(|list| albums(&list, &context));
    Ok(AlbumFile {
        albums: list.ok_or(Error::NotAlbums)?,
    })
}

fn albums(list: &Value, context: &Context) -> Option<Vec<Listed>> {
    let Value::List(all) = list else { return None };
    let albums: Option<Vec<Listed>> = all.iter().map(|a| listed(a, context)).collect();
    albums.filter(|a| a.len() <= MOST_ALBUMS)
}

/// A file with albums, without a library to compare it with.
#[cfg(feature = "fuzzing")]
pub fn fuzz_albums(data: &[u8]) {
    let Some(list) = plist::read(data) else {
        return;
    };
    // What was understood can be written. Characters that XML does not have are lost the first
    // time, and then nothing changes any more.
    let again = |list: &Value| {
        let text = plist::write(list);
        let list = plist::read(text.as_bytes()).expect("written here");
        (list, text)
    };
    let (_, first) = again(&again(&list).0);
    assert_eq!(again(&plist::read(first.as_bytes()).unwrap()).1, first);
    let context = Context {
        offsets: vec![-18_000, 3600],
        modalities: ["CT", "MR", "SR"].map(String::from).into(),
        hours: true,
    };
    for album in albums(&list, &context).unwrap_or_default() {
        if let Content::Smart(filter) = album.content
            && let Ok(filter) = *filter
        {
            let _ = predicate(&filter, &|date, _| Some(day_number(date)? * 86_400));
        }
    }
}

fn listed(album: &Value, context: &Context) -> Option<Listed> {
    let name = album.get("name")?.text()?.trim().to_owned();
    if name.is_empty() || name.len() > LONGEST_NAME {
        return None;
    }
    let content = if album.get("smartAlbum").is_some_and(Value::is_true) {
        let own = album.get(FILTER).and_then(Value::text);
        let own = own.map(|f| serde_json::from_str(f).map_err(|_| NotExact::NotUnderstood));
        Content::Smart(Box::new(own.unwrap_or_else(|| {
            let rule = album.get("predicateString").and_then(Value::text);
            Rule::parse(rule.ok_or(NotExact::NotUnderstood)?)?.to_filter(context)
        })))
    } else {
        let studies = match album.get("studies") {
            None => &[][..],
            Some(Value::List(all)) => all,
            Some(_) => return None,
        };
        let text = |study: &Value, key| {
            let text = study.get(key)?.text()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let entry = |study: &Value| Entry {
            // One without counts as missing.
            uid: text(study, "studyInstanceUID").unwrap_or_default(),
            patient_id: text(study, "patientID"),
        };
        Content::Studies(studies.iter().map(entry).collect())
    };
    Some(Listed { name, content })
}

/// The studies that were put into an album by hand, each for itself.
fn studies_of(library: &Library, album: AlbumId) -> Result<Vec<StudyRow>> {
    let query = StudyQuery {
        album: Some(album),
        separate: true,
        ..StudyQuery::default()
    };
    Ok(library.studies(&query)?.rows)
}

/// What adding the albums would do. Changes nothing.
pub fn compare_albums(file: &AlbumFile, library: &Library) -> Result<Vec<AlbumComing>> {
    let there = library.albums()?;
    let mut by_uid: HashMap<String, Vec<(StudyId, String)>> = HashMap::new();
    let all = StudyQuery {
        separate: true,
        ..StudyQuery::default()
    };
    if file
        .albums
        .iter()
        .any(|a| matches!(a.content, Content::Studies(_)))
    {
        for row in library.studies(&all)?.rows {
            if let Some(uid) = row.study_instance_uid {
                let id = row.patient_id.trim().to_owned();
                by_uid.entry(uid).or_default().push((row.id, id));
            }
        }
    }
    let mut out: Vec<AlbumComing> = Vec::new();
    for album in &file.albums {
        let same = |a: &&Album| a.name == album.name;
        let known = there.iter().find(same);
        // Two of one name in the file: the second cannot be another one.
        let twice = out.iter().any(|a| a.name == album.name);
        let mut coming = AlbumComing {
            name: album.name.clone(),
            smart: matches!(album.content, Content::Smart(_)),
            step: AlbumStep::New,
            filter: None,
            studies: Vec::new(),
            there: 0,
            missing: 0,
            other_patient: 0,
        };
        match &album.content {
            Content::Smart(_) if known.is_some() || twice => coming.step = AlbumStep::Kept,
            Content::Smart(filter) => match &**filter {
                Err(why) => coming.step = AlbumStep::NotReadable(*why),
                Ok(filter) => coming.filter = Some(filter.clone()),
            },
            Content::Studies(entries) => {
                let mut inside: HashSet<StudyId> = HashSet::new();
                match known {
                    _ if twice => coming.step = AlbumStep::Kept,
                    Some(album) if album.kind == AlbumKind::Manual => {
                        inside.extend(studies_of(library, album.id)?.iter().map(|s| s.id));
                        coming.step = AlbumStep::Joins(album.id);
                    }
                    Some(_) => coming.step = AlbumStep::Kept,
                    None => {}
                }
                for entry in entries {
                    let found = by_uid.get(&entry.uid).map_or(&[][..], Vec::as_slice);
                    let fits = |s: &&(StudyId, String)| match &entry.patient_id {
                        Some(id) => *id == s.1,
                        // Nobody can say whose it is, unless there is only one.
                        None => found.len() == 1,
                    };
                    let fitting: Vec<StudyId> = found.iter().filter(fits).map(|s| s.0).collect();
                    match (found.is_empty(), fitting.is_empty()) {
                        (true, _) => coming.missing += 1,
                        (_, true) => coming.other_patient += 1,
                        _ => {}
                    }
                    for study in fitting {
                        match inside.insert(study) {
                            true => coming.studies.push(study),
                            false => coming.there += 1,
                        }
                    }
                }
                if coming.step == AlbumStep::Kept {
                    coming.studies.clear();
                }
            }
        }
        out.push(coming);
    }
    Ok(out)
}

/// Adds the albums and says how many. Doing it again after it was cut off adds what is
/// missing, and nothing twice.
pub fn add_albums(library: &Library, albums: &[AlbumComing]) -> Result<usize> {
    let mut done = 0;
    for album in albums.iter().filter(|a| a.changes()) {
        let id = match (&album.step, &album.filter) {
            (AlbumStep::Joins(id), _) => *id,
            // Somebody may have made it since it was compared.
            _ if library.albums()?.iter().any(|a| a.name == album.name) => continue,
            (_, Some(filter)) => library.create_smart_album(&album.name, filter)?,
            _ => library.create_album(&album.name)?,
        };
        // One that is gone since does not hold up the others.
        for study in &album.studies {
            match library.add_to_album(id, &[*study]) {
                Ok(()) | Err(viewer_library::Error::NotFound("study")) => {}
                Err(e) => return Err(e.into()),
            }
        }
        done += 1;
    }
    Ok(done)
}

/// Writes all albums of the library. `utc` turns a local date (`YYYYMMDD`) and time
/// (`HHMMSS` or empty) into seconds since 1970. The file names patients, as that of Horos.
pub fn save_albums(
    library: &Library,
    path: &Path,
    utc: &dyn Fn(&str, &str) -> Option<i64>,
) -> Result<AlbumsSaved> {
    let mut saved = AlbumsSaved::default();
    let mut all = Vec::new();
    let text = |t: &str| Value::Text(t.to_owned());
    for album in library.albums()? {
        let mut entry = BTreeMap::from([
            ("name".to_owned(), text(&album.name)),
            (VERSION.to_owned(), Value::Number(1.0)),
        ]);
        match &album.kind {
            // Nobody knows what it finds.
            AlbumKind::Unreadable => continue,
            AlbumKind::Smart(filter) => {
                let rule = predicate(filter, utc);
                saved.not_for_horos += usize::from(rule.is_none());
                let rule = rule.unwrap_or_else(|| "FALSEPREDICATE".into());
                let own = serde_json::to_string(filter);
                let own = own.map_err(|_| Error::Library(viewer_library::Error::Filter))?;
                entry.insert("smartAlbum".into(), Value::Bool(true));
                entry.insert("predicateString".into(), Value::Text(rule));
                entry.insert(FILTER.into(), Value::Text(own));
            }
            AlbumKind::Manual => {
                let rows = studies_of(library, album.id)?;
                let known = rows.iter().filter(|r| r.study_instance_uid.is_some());
                let studies: Vec<Value> = known.map(|r| study(r, utc)).collect();
                saved.studies += studies.len();
                saved.without_uid += rows.len() - studies.len();
                entry.insert("studies".into(), Value::List(studies));
            }
        }
        saved.albums += 1;
        all.push(Value::Dict(entry));
    }
    let written = write_whole(path, plist::write(&Value::List(all)).as_bytes());
    written.map_err(Error::io("write the file"))?;
    Ok(saved)
}

fn study(row: &StudyRow, utc: &dyn Fn(&str, &str) -> Option<i64>) -> Value {
    let uid = row.study_instance_uid.as_deref().unwrap_or_default();
    let modality = row.modalities.join("\\");
    let texts = [
        ("studyInstanceUID", uid),
        ("patientName", row.patient_name.as_str()),
        ("patientID", row.patient_id.as_str()),
        ("name", row.description.as_str()),
        ("modality", modality.as_str()),
        ("accessionNumber", row.accession_number.as_str()),
    ];
    let texts = texts.into_iter().filter(|(_, v)| !v.is_empty());
    let texts = texts.map(|(k, v)| (k.to_owned(), Value::Text(v.to_owned())));
    let dates = [
        ("date", utc(&row.study_date, &row.study_time)),
        ("dateOfBirth", utc(&row.patient_birth_date, "")),
    ];
    let dates = dates
        .into_iter()
        .filter_map(|(k, v)| Some((k.to_owned(), Value::Date(v?))));
    Value::Dict(texts.chain(dates).collect())
}

/// Never half: beside it first, then in its place.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".part");
    let beside = Path::new(&beside);
    let done = std::fs::File::create(beside)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(beside, path));
    if done.is_err() {
        let _ = std::fs::remove_file(beside);
    }
    done
}

/// The rule in the words of Horos. It finds a modality also as a part of another one, as its
/// own albums do. `None` when it has no words for it.
fn predicate(f: &StudyFilter, utc: &dyn Fn(&str, &str) -> Option<i64>) -> Option<String> {
    let texts = [
        &f.text,
        &f.patient_name,
        &f.patient_id,
        &f.accession_number,
        &f.description,
        &f.comment,
    ];
    let days = f.added_within_days.or(f.opened_within_days);
    let others = [f.has_comment, f.locked].contains(&Some(false)) || f.has_key_images.is_some();
    if others || days.is_some() || texts.iter().any(|t| !t.trim().is_empty()) {
        return None;
    }
    let day = |n: u32| {
        Some(match n {
            0 => "$NSDATE_TODAY",
            1 => "$NSDATE_YESTERDAY",
            2 => "$NSDATE_2DAYS",
            7 => "$NSDATE_WEEK",
            31 => "$NSDATE_MONTH",
            62 => "$NSDATE_2MONTHS",
            93 => "$NSDATE_3MONTHS",
            365 => "$NSDATE_YEAR",
            _ => return None,
        })
    };
    let hour = |n: u32| {
        Some(match n {
            1 => "$NSDATE_LASTHOUR",
            6 => "$NSDATE_LAST6HOURS",
            12 => "$NSDATE_LAST12HOURS",
            _ => return None,
        })
    };
    let mut terms = Vec::new();
    if !f.modalities.is_empty() {
        let plain = |m: &String| m.bytes().all(|b| b.is_ascii_alphanumeric());
        if !f.modalities.iter().all(plain) {
            return None;
        }
        let one = |m: &String| format!("modality CONTAINS \"{m}\"");
        let any: Vec<String> = f.modalities.iter().map(one).collect();
        terms.push(format!("({})", any.join(" OR ")));
    }
    match &f.study_date {
        None => {}
        Some(DateRange::LastDays(n) | DateRange::SinceDays(n)) => {
            terms.push(format!("(date >= {})", day(*n)?));
        }
        Some(DateRange::DaysAgo(0)) => terms.push(format!("(date >= {})", day(0)?)),
        Some(DateRange::DaysAgo(n)) => {
            terms.push(format!("(date >= {} AND date < {})", day(*n)?, day(n - 1)?));
        }
        Some(DateRange::LastHours(n)) => terms.push(format!("(date >= {})", hour(*n)?)),
        Some(DateRange::Between { from, to }) => {
            const REFERENCE: i64 = 978_307_200;
            for (end, sign, time) in [(from, ">=", "000000"), (to, "<=", "235959")] {
                if let Some(end) = end {
                    day_number(end)?;
                    let at = utc(end, time)? - REFERENCE;
                    terms.push(format!("(date {sign} CAST({at}, \"NSDate\"))"));
                }
            }
        }
    }
    if let Some(n) = f.added_within_hours {
        terms.push(format!("(dateAdded >= {})", hour(n)?));
    }
    if let Some(n) = f.opened_within_hours {
        terms.push(format!("(dateOpened >= {})", hour(n)?));
    }
    if !f.statuses.is_empty() {
        let list: Vec<_> = f.statuses.iter().map(|s| (*s as i64).to_string()).collect();
        terms.push(format!("(stateText IN {{{}}})", list.join(", ")));
    }
    if f.has_comment == Some(true) {
        terms.push("(comment != '' AND comment != NIL)".into());
    }
    if f.locked == Some(true) {
        terms.push("(lockedStudy == 1)".into());
    }
    Some(match terms.is_empty() {
        true => "TRUEPREDICATE".into(),
        false => terms.join(" AND "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_library::StudyStatus;

    /// Two hours ahead of UTC.
    fn utc(date: &str, time: &str) -> Option<i64> {
        let n = |at: usize| {
            time.get(at..at + 2)
                .map_or(0, |t| t.parse::<i64>().unwrap())
        };
        Some(day_number(date)? * 86_400 + n(0) * 3600 + n(2) * 60 + n(4) - 7200)
    }

    #[test]
    fn rules_in_the_words_of_horos() {
        let none = StudyFilter::default;
        let context = Context {
            offsets: vec![7200],
            hours: true,
            ..Context::default()
        };
        let day = |d: &str| Some(d.to_owned());
        // Those that say exactly the same are read back as they were.
        for filter in [
            none(),
            StudyFilter {
                added_within_hours: Some(1),
                ..none()
            },
            StudyFilter {
                opened_within_hours: Some(6),
                study_date: Some(DateRange::LastHours(12)),
                ..none()
            },
            StudyFilter {
                study_date: Some(DateRange::SinceDays(7)),
                has_comment: Some(true),
                locked: Some(true),
                statuses: vec![StudyStatus::Unread, StudyStatus::Validated],
                ..none()
            },
            StudyFilter {
                study_date: Some(DateRange::Between {
                    from: day("20240229"),
                    to: day("20241231"),
                }),
                ..none()
            },
        ] {
            let rule = predicate(&filter, &utc).unwrap();
            let read = Rule::parse(&rule).and_then(|r| r.to_filter(&context));
            assert!(read == Ok(filter), "{rule}");
        }
        let of = |filter| predicate(&filter, &utc);
        let yesterday = StudyFilter {
            modalities: vec!["CT".into(), "MR".into()],
            study_date: Some(DateRange::DaysAgo(1)),
            ..none()
        };
        assert_eq!(
            of(yesterday).unwrap(),
            "(modality CONTAINS \"CT\" OR modality CONTAINS \"MR\") AND \
             (date >= $NSDATE_YESTERDAY AND date < $NSDATE_TODAY)"
        );
        // Nothing is left out in silence.
        for filter in [
            StudyFilter {
                patient_name: "x".into(),
                ..none()
            },
            StudyFilter {
                added_within_days: Some(1),
                ..none()
            },
            StudyFilter {
                has_key_images: Some(true),
                ..none()
            },
            StudyFilter {
                locked: Some(false),
                ..none()
            },
            StudyFilter {
                modalities: vec!["C\" OR".into()],
                ..none()
            },
            StudyFilter {
                study_date: Some(DateRange::SinceDays(5)),
                ..none()
            },
        ] {
            assert_eq!(of(filter), None);
        }
    }
}
