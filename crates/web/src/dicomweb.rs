//! For other programs: DICOMweb (PS3.18), searching with QIDO-RS and retrieving with WADO-RS,
//! and the older WADO-URI. Storing (STOW-RS) is not offered.

use std::fs::File;
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use dicom_core::header::{HasLength, Header};
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::InMemDicomObject;
use dicom_object::meta::FileMetaTableBuilder;
use dicom_transfer_syntax_registry::entries::EXPLICIT_VR_LITTLE_ENDIAN;
use hyper::Response;
use hyper::header::HeaderValue;
use serde_json::{Map, Value, json as value};
use viewer_dicom_core::DicomFile;
use viewer_library::{DateRange, StoredFile, StudyFilter, StudyRow};
use viewer_types::{FrameRef, VoiFunction, Window};

use crate::api::copy;
use crate::body::{Answer, Kept, answer as answer_with, pieces, whole};
use crate::model::{Account, AccountId, Action};
use crate::parse::{self, Accepted, Outcome, Refusal, accept, dates, frames, matches, number, uid};
use crate::picture::{load, shown};
use crate::route::Asked;
use crate::session::token;
use crate::site::{FAILED, HIDDEN, NOT_THERE, Seen, SeriesOf, Site};
use crate::store::lock;

const EXPLICIT: &str = uids::EXPLICIT_VR_LITTLE_ENDIAN;
const JSON: &str = "application/dicom+json";
const MOST: usize = 1000;
const USUAL: usize = 100;
/// Larger files are only sent as they are.
const MOST_IN_MEMORY: u64 = 256 << 20;

const NOT_ACCEPTABLE: Refusal = Refusal(406, "this cannot be given in a form that is accepted");
const NO_FILES: Refusal = Refusal(403, "this account cannot take files");

pub(crate) async fn answer(
    asked: &Asked,
    account: Account,
    path: &[&str],
) -> Outcome<Response<Answer>> {
    match path {
        ["studies"] => studies(asked, account).await,
        ["studies", study, "series"] => series(asked, account, uid(study)?).await,
        ["studies", study, "instances"] => instances(asked, account, uid(study)?, None).await,
        ["studies", study, "series", series, "instances"] => {
            instances(asked, account, uid(study)?, Some(uid(series)?)).await
        }
        ["studies", study, rest @ ..] => {
            let (series, rest) = match rest {
                ["series", series, rest @ ..] => (Some(uid(series)?), rest),
                rest => (None, rest),
            };
            let (instance, rest) = match (series, rest) {
                (Some(_), ["instances", instance, rest @ ..]) => (Some(uid(instance)?), rest),
                (_, rest) => (None, rest),
            };
            let place = Place {
                study: uid(study)?.to_owned(),
                series: series.map(str::to_owned),
                instance: instance.map(str::to_owned),
            };
            retrieve(asked, account, place, rest).await
        }
        _ => Err(NOT_THERE),
    }
}

// Searching

/// The conditions of a search. One that is not known is refused, because leaving it out would
/// give more than was asked for.
struct Search {
    conditions: Vec<(&'static str, String)>,
    limit: usize,
    offset: usize,
}

/// Keyword, and tag as eight digits.
type Keys = &'static [(&'static str, &'static str)];

const STUDY_KEYS: Keys = &[
    ("StudyDate", "00080020"),
    ("AccessionNumber", "00080050"),
    ("ModalitiesInStudy", "00080061"),
    ("ReferringPhysicianName", "00080090"),
    ("StudyDescription", "00081030"),
    ("PatientName", "00100010"),
    ("PatientID", "00100020"),
    ("PatientBirthDate", "00100030"),
    ("StudyInstanceUID", "0020000D"),
    ("StudyID", "00200010"),
];
const SERIES_KEYS: Keys = &[
    ("Modality", "00080060"),
    ("SeriesDescription", "0008103E"),
    ("SeriesInstanceUID", "0020000E"),
    ("SeriesNumber", "00200011"),
];
const INSTANCE_KEYS: Keys = &[
    ("SOPClassUID", "00080016"),
    ("SOPInstanceUID", "00080018"),
    ("InstanceNumber", "00200013"),
];

impl Search {
    fn read(asked: &Asked, keys: Keys) -> Outcome<Self> {
        let mut out = Self {
            conditions: Vec::new(),
            limit: USUAL,
            offset: 0,
        };
        for (name, value) in parse::query(&asked.parts.uri)? {
            match name.as_str() {
                "limit" => out.limit = number::<usize>(&value)?.min(MOST),
                "offset" => out.offset = number(&value)?,
                // What is there is always given, and nobody has to rely on it.
                "includefield" | "fuzzymatching" => {}
                name => {
                    let key = keys
                        .iter()
                        .find(|(word, tag)| *word == name || tag.eq_ignore_ascii_case(name));
                    let key = key.ok_or(Refusal(400, "this condition is not known here"))?;
                    if out.conditions.iter().any(|(k, _)| *k == key.0) {
                        return Err(Refusal(400, "a condition is there twice"));
                    }
                    if !value.is_empty() {
                        out.conditions.push((key.0, value));
                    }
                }
            }
        }
        Ok(out)
    }

    fn get(&self, key: &str) -> Option<&str> {
        let mut all = self.conditions.iter();
        all.find(|(k, _)| *k == key).map(|(_, v)| v.as_str())
    }

    /// Whether `value` fits, also when nothing is asked for it.
    fn fits(&self, key: &str, value: &str) -> bool {
        self.get(key).is_none_or(|pattern| matches(pattern, value))
    }

    fn uids(&self, key: &str) -> Outcome<Option<Vec<String>>> {
        let Some(list) = self.get(key) else {
            return Ok(None);
        };
        let all = list.split([',', '\\']).map(|u| uid(u).map(str::to_owned));
        let all: Vec<String> = all.collect::<Outcome<_>>()?;
        Ok(Some(all))
    }

    /// The page that was asked for, and whether there are more.
    fn page<T>(&self, all: Vec<T>) -> (Vec<T>, bool) {
        let more = all.len() > self.offset.saturating_add(self.limit);
        let page = all.into_iter().skip(self.offset).take(self.limit);
        (page.collect(), more)
    }
}

fn found(rows: Vec<Value>, more: bool) -> Response<Answer> {
    let bytes = Value::Array(rows).to_string();
    let mut out = whole(JSON, bytes);
    if more {
        let text = "299 - \"There are more results; use offset\"";
        out.headers_mut()
            .insert("warning", HeaderValue::from_static(text));
    }
    out
}

/// Attributes in the JSON of PS3.18 F. Empty ones are left out.
#[derive(Default)]
struct Attributes(Map<String, Value>);

impl Attributes {
    fn texts(mut self, tag: Tag, vr: &str, values: &[String]) -> Self {
        let values: Vec<&String> = values.iter().filter(|v| !v.is_empty()).collect();
        if !values.is_empty() {
            self.put(tag, vr, value!(values));
        }
        self
    }

    fn put(&mut self, tag: Tag, vr: &str, values: Value) {
        let key = format!("{:04X}{:04X}", tag.0, tag.1);
        self.0.insert(key, value!({ "vr": vr, "Value": values }));
    }

    fn text(self, tag: Tag, vr: &str, text: &str) -> Self {
        self.texts(tag, vr, &[text.to_owned()])
    }

    fn number(mut self, tag: Tag, vr: &str, n: Option<i64>) -> Self {
        if let Some(n) = n {
            self.put(tag, vr, value!([n]));
        }
        self
    }

    fn name(mut self, tag: Tag, name: &str) -> Self {
        let mut groups = Map::new();
        for (kind, text) in ["Alphabetic", "Ideographic", "Phonetic"]
            .iter()
            .zip(name.split('='))
        {
            if !text.is_empty() {
                groups.insert((*kind).into(), text.into());
            }
        }
        if !groups.is_empty() {
            self.put(tag, "PN", value!([groups]));
        }
        self
    }

    fn json(self) -> Value {
        Value::Object(self.0)
    }
}

fn study_json(base: &str, r: &StudyRow) -> Value {
    let study = r.study_instance_uid.as_deref().unwrap_or_default();
    Attributes::default()
        .text(tags::SPECIFIC_CHARACTER_SET, "CS", "ISO_IR 192")
        .text(tags::STUDY_DATE, "DA", &r.study_date)
        .text(tags::STUDY_TIME, "TM", &r.study_time)
        .text(tags::ACCESSION_NUMBER, "SH", &r.accession_number)
        .text(tags::INSTANCE_AVAILABILITY, "CS", "ONLINE")
        .texts(tags::MODALITIES_IN_STUDY, "CS", &r.modalities)
        .name(tags::REFERRING_PHYSICIAN_NAME, &r.referring_physician)
        .text(tags::STUDY_DESCRIPTION, "LO", &r.description)
        .text(
            tags::RETRIEVE_URL,
            "UR",
            &format!("{base}/dicom-web/studies/{study}"),
        )
        .name(tags::PATIENT_NAME, &r.patient_name)
        .text(tags::PATIENT_ID, "LO", &r.patient_id)
        .text(tags::PATIENT_BIRTH_DATE, "DA", &r.patient_birth_date)
        .text(tags::PATIENT_SEX, "CS", &r.patient_sex)
        .text(tags::STUDY_INSTANCE_UID, "UI", study)
        .text(tags::STUDY_ID, "SH", &r.study_id)
        .number(
            tags::NUMBER_OF_STUDY_RELATED_SERIES,
            "IS",
            Some(r.series_count.into()),
        )
        .number(
            tags::NUMBER_OF_STUDY_RELATED_INSTANCES,
            "IS",
            Some(r.image_count.into()),
        )
        .json()
}

async fn studies(asked: &Asked, account: Account) -> Outcome<Response<Answer>> {
    let search = Search::read(asked, STUDY_KEYS)?;
    let wanted = search.uids("StudyInstanceUID")?;
    let day = search.get("StudyDate").map(dates).transpose()?;
    let born = search.get("PatientBirthDate").map(dates).transpose()?;
    let own = account.clone();
    let base = asked.base();
    let rows = asked.site.on_thread(move |site| {
        // The library finds at least these, and `fits` decides.
        let word = |key| parse::pieces(search.get(key).unwrap_or_default());
        let filter = StudyFilter {
            patient_name: word("PatientName"),
            patient_id: word("PatientID"),
            accession_number: word("AccessionNumber"),
            description: word("StudyDescription"),
            study_date: day
                .clone()
                .map(|(from, to)| DateRange::Between { from, to }),
            ..StudyFilter::default()
        };
        let within = |range: &Option<(Option<String>, Option<String>)>, date: &str| {
            range.as_ref().is_none_or(|(from, to)| {
                !date.is_empty()
                    && from.as_deref().is_none_or(|f| f <= date)
                    && to.as_deref().is_none_or(|t| date <= t)
            })
        };
        let fits = |r: &StudyRow| {
            let kind = search.get("ModalitiesInStudy");
            r.study_instance_uid.is_some()
                && search.fits("PatientName", &r.patient_name)
                && search.fits("PatientID", &r.patient_id)
                && search.fits("AccessionNumber", &r.accession_number)
                && search.fits("StudyDescription", &r.description)
                && search.fits("ReferringPhysicianName", &r.referring_physician)
                && search.fits("StudyID", &r.study_id)
                && kind.is_none_or(|k| r.modalities.iter().any(|m| matches(k, m)))
                && within(&day, &r.study_date)
                && within(&born, &r.patient_birth_date)
        };
        let (rows, more) = match wanted {
            None => site.studies(&own, &filter, search.offset, search.limit, Some(&fits))?,
            Some(uids) => {
                let mut rows = Vec::new();
                for uid in uids {
                    match site.studies_by_uid(&own, &uid) {
                        Ok(more) => rows.extend(more.into_iter().map(|s| s.row).filter(fits)),
                        Err(NOT_THERE | HIDDEN) => {}
                        Err(e) => return Err(e),
                    }
                }
                search.page(rows)
            }
        };
        let rows = rows.iter().map(|r| study_json(&base, r)).collect();
        Ok(found(rows, more))
    });
    let rows = rows.await?;
    asked.log(&account, Action::WebSearch, None).await;
    Ok(rows)
}

async fn series(asked: &Asked, account: Account, study: &str) -> Outcome<Response<Answer>> {
    let search = Search::read(asked, SERIES_KEYS)?;
    let wanted = search.uids("SeriesInstanceUID")?;
    let (study, base) = (study.to_owned(), asked.base());
    let own = account.clone();
    let rows = asked.site.on_thread(move |site| {
        let mut out = Vec::new();
        for row in site.studies_by_uid(&own, &study)? {
            for (uid, parts) in site.series_by_uid(&row)? {
                let first = &parts[0];
                let number = first.series_number.map(i64::from);
                let digits = number.map(|n| n.to_string()).unwrap_or_default();
                if !(wanted.as_ref().is_none_or(|w| w.contains(&uid))
                    && search.fits("Modality", &first.modality)
                    && search.fits("SeriesDescription", &first.description)
                    && search.fits("SeriesNumber", &digits))
                {
                    continue;
                }
                let images: u32 = parts.iter().map(|p| p.image_count).sum();
                let url = format!("{base}/dicom-web/studies/{study}/series/{uid}");
                let one = Attributes::default()
                    .text(tags::SPECIFIC_CHARACTER_SET, "CS", "ISO_IR 192")
                    .text(tags::MODALITY, "CS", &first.modality)
                    .text(tags::SERIES_DATE, "DA", &first.date)
                    .text(tags::SERIES_TIME, "TM", &first.time)
                    .text(tags::SERIES_DESCRIPTION, "LO", &first.description)
                    .text(tags::RETRIEVE_URL, "UR", &url)
                    .text(tags::STUDY_INSTANCE_UID, "UI", &study)
                    .text(tags::SERIES_INSTANCE_UID, "UI", &uid)
                    .number(tags::SERIES_NUMBER, "IS", number)
                    .number(
                        tags::NUMBER_OF_SERIES_RELATED_INSTANCES,
                        "IS",
                        Some(images.into()),
                    );
                out.push(one.json());
            }
        }
        let (rows, more) = search.page(out);
        Ok(found(rows, more))
    });
    let rows = rows.await?;
    asked.log(&account, Action::WebSearch, None).await;
    Ok(rows)
}

async fn instances(
    asked: &Asked,
    account: Account,
    study: &str,
    series: Option<&str>,
) -> Outcome<Response<Answer>> {
    let search = Search::read(asked, INSTANCE_KEYS)?;
    let wanted = search.uids("SOPInstanceUID")?;
    let class = search.uids("SOPClassUID")?;
    let (study, series) = (study.to_owned(), series.map(str::to_owned));
    let (base, own) = (asked.base(), account.clone());
    let rows = asked.site.on_thread(move |site| {
        let mut out = Vec::new();
        for row in site.studies_by_uid(&own, &study)? {
            let all = site.series_by_uid(&row)?;
            let mut numbers = std::collections::HashMap::new();
            for part in site.series(&row)? {
                let entries = site.library.frame_entries(part.id);
                for entry in entries.map_err(|_| FAILED)? {
                    let known = numbers.entry(entry.image).or_insert((None, 0u32));
                    *known = (entry.instance_number, known.1 + 1);
                }
            }
            for (file, uid) in files_of(site, &row, &all, series.as_deref())? {
                let Some(sop) = &file.sop_instance_uid else {
                    continue;
                };
                let of_class = file.sop_class_uid.as_deref().unwrap_or_default();
                let known = numbers.get(&file.image).copied();
                let (number, frames) = known.unwrap_or_default();
                let digits = number.map(|n| n.to_string()).unwrap_or_default();
                if !(wanted.as_ref().is_none_or(|w| w.contains(sop))
                    && class
                        .as_ref()
                        .is_none_or(|c| c.iter().any(|c| c == of_class))
                    && search.fits("InstanceNumber", &digits))
                {
                    continue;
                }
                let url = format!("{base}/dicom-web/studies/{study}/series/{uid}/instances/{sop}");
                let one = Attributes::default()
                    .text(tags::SOP_CLASS_UID, "UI", of_class)
                    .text(tags::SOP_INSTANCE_UID, "UI", sop)
                    .text(tags::INSTANCE_AVAILABILITY, "CS", "ONLINE")
                    .text(tags::RETRIEVE_URL, "UR", &url)
                    .text(tags::STUDY_INSTANCE_UID, "UI", &study)
                    .text(tags::SERIES_INSTANCE_UID, "UI", &uid)
                    .number(tags::INSTANCE_NUMBER, "IS", number.map(i64::from))
                    .number(
                        tags::NUMBER_OF_FRAMES,
                        "IS",
                        (frames > 1).then_some(frames.into()),
                    );
                out.push(one.json());
            }
        }
        let (rows, more) = search.page(out);
        Ok(found(rows, more))
    });
    let rows = rows.await?;
    asked.log(&account, Action::WebSearch, None).await;
    Ok(rows)
}

// Retrieving

struct Place {
    study: String,
    series: Option<String>,
    instance: Option<String>,
}

/// What a file says about itself, for the few series that are made of several.
pub(crate) fn series_in(file: &StoredFile) -> Option<String> {
    let object = header_of(file)?;
    let text = object.element(tags::SERIES_INSTANCE_UID).ok()?.to_str();
    let text = text.ok()?.trim_end_matches([' ', '\0']).to_owned();
    parse::is_uid(&text).then_some(text)
}

/// Files with the UID of their series.
fn files_of(
    site: &Site,
    study: &Seen,
    all: &[SeriesOf],
    series: Option<&str>,
) -> Outcome<Vec<(StoredFile, String)>> {
    let files = site.files(study)?;
    let mut out = Vec::new();
    for file in files {
        let holds = |s: &&SeriesOf| s.1.iter().any(|r| r.id == file.series);
        let mut of = all.iter().filter(holds);
        let uid = match (of.next(), of.next()) {
            (Some((uid, _)), None) => uid.clone(),
            (Some(_), Some(_)) => match series_in(&file) {
                Some(uid) => uid,
                None => continue,
            },
            _ => continue,
        };
        if series.is_none_or(|s| s == uid) {
            out.push((file, uid));
        }
    }
    Ok(out)
}

impl Place {
    /// Only of studies that the account may see. Never empty.
    fn files(&self, site: &Site, account: &Account) -> Outcome<Vec<StoredFile>> {
        let mut out = Vec::new();
        for study in site.studies_by_uid(account, &self.study)? {
            let all = site.series_by_uid(&study)?;
            let Some(instance) = &self.instance else {
                let files = files_of(site, &study, &all, self.series.as_deref())?;
                out.extend(files.into_iter().map(|f| f.0));
                continue;
            };
            // Without a list of the whole study for each of its images.
            let files = site.library.files_by_sop_instance_uid(instance);
            for file in files.map_err(|_| FAILED)? {
                let in_series = |uid: &String| {
                    let parts = all.iter().find(|s| s.0 == *uid).map(|s| &s.1);
                    let holds = parts.is_some_and(|p| p.iter().any(|r| r.id == file.series));
                    let several = all
                        .iter()
                        .filter(|s| s.1.iter().any(|r| r.id == file.series))
                        .nth(1)
                        .is_some();
                    holds && (!several || series_in(&file).as_ref() == Some(uid))
                };
                let here = file.study == study.row.id && study.holds(file.image);
                if here && self.series.as_ref().is_none_or(in_series) {
                    out.push(file);
                }
            }
        }
        match out.is_empty() {
            true => Err(NOT_THERE),
            false => Ok(out),
        }
    }
}

/// How files are to be sent.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Syntax {
    AsStored,
    Explicit,
}

fn wanted_syntax(accepted: &[Accepted], files: &[StoredFile]) -> Outcome<Syntax> {
    // PS3.18 8.7.3.5.2: without a word about it, everything is sent uncompressed.
    if accepted.is_empty() {
        return Ok(Syntax::Explicit);
    }
    for one in accepted {
        let dicom = match one.multipart {
            true => ["application/dicom", "*/*", "application/*"].contains(&one.media.as_str()),
            false => ["*/*", "multipart/*"].contains(&one.media.as_str()),
        };
        if !dicom {
            continue;
        }
        match one.transfer_syntax.as_deref() {
            Some("*") => return Ok(Syntax::AsStored),
            None | Some(EXPLICIT) => return Ok(Syntax::Explicit),
            Some(syntax) if files.iter().all(|f| f.transfer_syntax_uid == syntax) => {
                return Ok(Syntax::AsStored);
            }
            Some(_) => {}
        }
    }
    Err(NOT_ACCEPTABLE)
}

async fn retrieve(
    asked: &Asked,
    account: Account,
    place: Place,
    rest: &[&str],
) -> Outcome<Response<Answer>> {
    let accepted = accept(&asked.parts.headers)?;
    let one = place.instance.is_some();
    let own = account.clone();
    let need_files = !matches!(
        rest,
        ["metadata"] | ["rendered"] | ["frames", _, "rendered"]
    );
    if need_files && !account.files {
        return Err(NO_FILES);
    }
    let files = asked.site.on_thread(move |s| place.files(s, &own)).await?;
    let study = files.first().map(|f| f.study);
    let out = match rest {
        [] => {
            let syntax = wanted_syntax(&accepted, &files)?;
            let boundary = token().map_err(|_| FAILED)?;
            let kind =
                format!("multipart/related; type=\"application/dicom\"; boundary={boundary}");
            let (site, permit) = (asked.site.clone(), asked.site.long(account.id).await?);
            let id = account.id;
            let body = pieces(
                move |out| parts((&site, id), &files, syntax, &boundary, out),
                permit,
            );
            answer_with(&kind, body)
        }
        ["metadata"] => {
            let json = accepted.is_empty()
                || accepted.iter().any(|a| {
                    let kinds = [JSON, "application/json", "application/*", "*/*"];
                    !a.multipart && kinds.contains(&a.media.as_str())
                });
            if !json {
                return Err(NOT_ACCEPTABLE);
            }
            let (site, permit) = (asked.site.clone(), asked.site.long(account.id).await?);
            let id = account.id;
            let body = pieces(move |out| metadata((&site, id), &files, out), permit);
            answer_with(JSON, body)
        }
        ["frames", list] if one => {
            let list = frames(list)?;
            let raw = |a: &Accepted| {
                let kinds = ["application/octet-stream", "application/*", "*/*"];
                let kind = kinds.contains(&a.media.as_str()) && (a.multipart || a.media == "*/*");
                let syntax = a.transfer_syntax.as_deref();
                kind && syntax.is_none_or(|s| s == "*" || s == EXPLICIT)
            };
            if !accepted.is_empty() && !accepted.iter().any(raw) {
                return Err(NOT_ACCEPTABLE);
            }
            let boundary = token().map_err(|_| FAILED)?;
            let kind = format!(
                "multipart/related; type=\"application/octet-stream\"; boundary={boundary}"
            );
            raw_frames(asked, &account, files, list, boundary, &kind).await?
        }
        ["rendered"] if one => rendered(asked, account.id, files, 1, &accepted).await?,
        ["frames", frame, "rendered"] if one => {
            rendered(asked, account.id, files, number(frame)?, &accepted).await?
        }
        _ => return Err(NOT_THERE),
    };
    asked.log(&account, Action::WebRetrieve, study).await;
    Ok(out)
}

fn wrong(what: &'static str) -> io::Error {
    io::Error::other(what)
}

/// Every file as one part. One that cannot be made uncompressed is sent as it is, and its own
/// header says so: leaving it out would look as if it were not there.
fn parts(
    (site, account): (&Site, AccountId),
    files: &[StoredFile],
    syntax: Syntax,
    boundary: &str,
    out: &mut impl Write,
) -> io::Result<()> {
    for file in files {
        // Files with one Study Instance UID can be of several studies here.
        let out = &mut site.watched(account, file.study, true, out);
        let made = match syntax {
            Syntax::Explicit if file.transfer_syntax_uid != EXPLICIT => {
                explicit(site, account, file)?
            }
            _ => None,
        };
        let syntax = match made {
            Some(_) => EXPLICIT,
            None => file.transfer_syntax_uid.as_str(),
        };
        write!(
            out,
            "--{boundary}\r\nContent-Type: application/dicom; transfer-syntax={syntax}\r\n\r\n"
        )?;
        match made {
            Some(kept) => out.write_all(&kept.bytes)?,
            None => copy(&mut File::open(&file.path)?, out)?,
        }
        out.write_all(b"\r\n")?;
    }
    write!(out, "--{boundary}--\r\n")
}

/// Bytes of the file without compression, as far as its header tells.
fn uncompressed_size(file: &StoredFile) -> Option<u64> {
    let length = std::fs::metadata(&file.path).ok()?.len();
    let open = DicomFile::open(&file.path).ok()?;
    let pixels = open.metadata().image.map_or(0, |i| {
        [i.samples_per_pixel, i.bits_allocated.div_ceil(8), i.frames]
            .iter()
            .fold(u64::from(i.rows) * u64::from(i.columns), |all, n| {
                all.saturating_mul((*n).into())
            })
    });
    Some(length.max(pixels))
}

/// The file in Explicit VR Little Endian. `None` when it is too large for that, or cannot be
/// read. An error when there is no memory left.
fn explicit(site: &Site, account: AccountId, file: &StoredFile) -> io::Result<Option<Kept>> {
    /// A file that is taken apart needs more memory than it is long.
    static ONE: Mutex<()> = Mutex::new(());
    let size = catch_unwind(AssertUnwindSafe(|| uncompressed_size(file)));
    let size = size.ok().flatten().filter(|n| *n <= MOST_IN_MEMORY);
    let Some(size) = size else {
        return Ok(None);
    };
    let room = site.wait_for_room(account, size);
    let room = room.map_err(|_| wrong("no memory is left"))?;
    let _one = lock(&ONE);
    Ok(make_explicit(file).map(|bytes| Kept {
        bytes: bytes.into(),
        room,
    }))
}

fn make_explicit(file: &StoredFile) -> Option<Vec<u8>> {
    // A fault in a decoder is about this file only.
    let made = catch_unwind(AssertUnwindSafe(|| {
        let from = file.transfer_syntax_uid.as_str();
        let plain = [
            uids::IMPLICIT_VR_LITTLE_ENDIAN,
            viewer_net::uid::EXPLICIT_VR_BE,
            uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN,
        ];
        let meta = FileMetaTableBuilder::new()
            .media_storage_sop_class_uid(file.sop_class_uid.as_deref()?)
            .media_storage_sop_instance_uid(file.sop_instance_uid.as_deref()?)
            .transfer_syntax(EXPLICIT)
            .build()
            .ok()?;
        let mut out = vec![0; 128];
        out.extend(b"DICM");
        meta.write(&mut out).ok()?;
        if plain.contains(&from) {
            // `DicomFile` leaves out the pixels.
            let object = viewer_net::read_file(&file.path, MOST_IN_MEMORY).ok()?;
            let syntax = EXPLICIT_VR_LITTLE_ENDIAN.erased();
            object.write_dataset_with_ts(&mut out, &syntax).ok()?;
        } else {
            out.extend(viewer_pacs::uncompressed(&file.path, from)?);
        }
        Some(out)
    }));
    made.ok().flatten()
}

/// Everything before the pixels.
fn header_of(file: &StoredFile) -> Option<InMemDicomObject> {
    let length = std::fs::metadata(&file.path).ok()?.len();
    // Without pixels all of it is header.
    if !file.has_pixels && length > MOST_IN_MEMORY {
        return None;
    }
    Some(DicomFile::open(&file.path).ok()?.data_set().clone())
}

fn metadata(
    (site, account): (&Site, AccountId),
    files: &[StoredFile],
    out: &mut impl Write,
) -> io::Result<()> {
    out.write_all(b"[")?;
    for (i, file) in files.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        let made = catch_unwind(AssertUnwindSafe(|| describe(file)));
        let made = made.ok().flatten().ok_or(wrong("a file cannot be read"))?;
        let mut out = site.watched(account, file.study, false, out);
        out.write_all(made.as_bytes())?;
    }
    out.write_all(b"]")
}

/// The header of an image as JSON, without large binary values.
fn describe(file: &StoredFile) -> Option<String> {
    /// Tables of colours have this length.
    const LARGEST: u32 = 512;
    let mut object = header_of(file)?;
    let binary = [VR::OB, VR::OD, VR::OF, VR::OL, VR::OV, VR::OW, VR::UN];
    let large = |e: &DataElement<InMemDicomObject>| {
        let long = e.length().get().is_none_or(|l| l > LARGEST);
        binary.contains(&e.vr()) && long
    };
    let mut gone: Vec<Tag> = object
        .iter()
        .filter(|e| large(e) || e.tag().element() == 0)
        .map(|e| e.tag())
        .collect();
    gone.push(tags::ICON_IMAGE_SEQUENCE);
    for tag in gone {
        object.remove_element(tag);
    }
    if file.has_pixels {
        as_decoded(file, &mut object);
    }
    dicom_json::to_string(&object).ok()
}

/// `frames` gives decoded pixels, which can be arranged in another way than in the file.
fn as_decoded(file: &StoredFile, object: &mut InMemDicomObject) {
    let get = |tag| {
        object
            .element(tag)
            .ok()
            .and_then(|e| e.to_int::<u16>().ok())
    };
    let [samples, high, stored, allocated] = [
        tags::SAMPLES_PER_PIXEL,
        tags::HIGH_BIT,
        tags::BITS_STORED,
        tags::BITS_ALLOCATED,
    ]
    .map(get);
    let usual = samples == Some(1)
        && high.zip(stored).is_some_and(|(h, s)| h + 1 == s)
        && allocated.is_some_and(|a| a >= 8);
    if usual {
        return;
    }
    let frame = DicomFile::open(&file.path).and_then(|f| f.decode_stored(0));
    let Ok(frame) = frame else {
        return;
    };
    let image = frame.image;
    let mut put = |tag, v: u32| {
        object.put(DataElement::new(
            tag,
            VR::US,
            PrimitiveValue::from(v as u16),
        ));
    };
    put(tags::SAMPLES_PER_PIXEL, image.samples_per_pixel);
    put(tags::BITS_ALLOCATED, image.bits_allocated);
    put(tags::BITS_STORED, image.bits_stored);
    put(tags::HIGH_BIT, image.high_bit);
    put(tags::PIXEL_REPRESENTATION, image.signed.into());
    if image.samples_per_pixel > 1 {
        put(tags::PLANAR_CONFIGURATION, 0);
    }
    if let Some(term) = image.photometric.defined_term() {
        let element = DataElement::new(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, term);
        object.put(element);
    }
}

/// Several frames are decoded one by one while they are sent.
async fn raw_frames(
    asked: &Asked,
    account: &Account,
    mut files: Vec<StoredFile>,
    list: Vec<u32>,
    boundary: String,
    kind: &str,
) -> Outcome<Response<Answer>> {
    const UNREADABLE: Refusal = Refusal(406, "these pixels cannot be decoded");
    let file = files.swap_remove(0);
    let study = file.study;
    let decode = |open: &DicomFile, frame: u32| {
        let frame = open.decode_stored(frame - 1).map_err(|_| UNREADABLE)?;
        Ok(frame.data)
    };
    let head = format!(
        "--{boundary}\r\nContent-Type: application/octet-stream; \
         transfer-syntax={EXPLICIT}\r\n\r\n"
    );
    let end = format!("--{boundary}--\r\n");
    let first = list.first().copied().ok_or(NOT_THERE)?;
    let several = list.len() > 1;
    let (part, tail, id) = (head.clone(), end.clone(), account.id);
    let wanted = list.clone();
    // Whatever can be refused is refused before anything is sent.
    let work = move |site: &Site| {
        let open = DicomFile::open(&file.path).map_err(|_| UNREADABLE)?;
        if wanted.iter().any(|f| *f > open.frame_count()) {
            return Err(NOT_THERE);
        }
        let mut out = part.into_bytes();
        out.extend(decode(&open, first)?);
        out.extend(b"\r\n");
        if !several {
            out.extend(tail.as_bytes());
        }
        Ok((open, site.keep(id, out)?))
    };
    // First this, so that nothing in memory waits for it.
    let permit = match several {
        true => Some(asked.site.long(id).await?),
        false => None,
    };
    let (open, begin) = asked.site.on_thread(work).await?;
    let Some(permit) = permit else {
        return Ok(whole(kind, begin));
    };
    let site = asked.site.clone();
    let body = pieces(
        move |out| {
            let out = &mut site.watched(id, study, true, out);
            out.write_all(&begin.bytes)?;
            drop(begin);
            for frame in &list[1..] {
                let failed = |Refusal(_, why)| wrong(why);
                let made = catch_unwind(AssertUnwindSafe(|| decode(&open, *frame)));
                let made = made.map_err(|_| wrong("a fault in a decoder"))?;
                let bytes = made.map_err(failed)?;
                let room = site.wait_for_room(id, bytes.len() as u64);
                let _room = room.map_err(failed)?;
                out.write_all(head.as_bytes())?;
                out.write_all(&bytes)?;
                out.write_all(b"\r\n")?;
            }
            out.write_all(end.as_bytes())
        },
        permit,
    );
    Ok(answer_with(kind, body))
}

#[derive(Default)]
struct Look {
    window: Option<(Window, VoiFunction)>,
    within: Option<[u32; 2]>,
}

fn decimal(text: &str) -> Outcome<f64> {
    let number = text.trim().parse::<f64>().ok();
    let number = number.filter(|n| n.is_finite() && n.abs() < 1e12);
    number.ok_or(Refusal(400, "this is not a number"))
}

impl Look {
    fn of_rendered(asked: &Asked) -> Outcome<Self> {
        let mut out = Self::default();
        for (name, value) in parse::query(&asked.parts.uri)? {
            let parts: Vec<&str> = value.split(',').collect();
            match (name.as_str(), parts.as_slice()) {
                ("window", [center, width, function]) => {
                    let function = match function.to_ascii_lowercase().as_str() {
                        "linear" => VoiFunction::Linear,
                        "linear-exact" => VoiFunction::LinearExact,
                        "sigmoid" => VoiFunction::Sigmoid,
                        _ => return Err(Refusal(400, "this window function is not known")),
                    };
                    out.window = Some((window(center, width)?, function));
                }
                ("viewport", [width, height]) => {
                    out.within = Some([size(width)?, size(height)?]);
                }
                _ => return Err(Refusal(400, "this condition is not known here")),
            }
        }
        Ok(out)
    }
}

fn window(center: &str, width: &str) -> Outcome<Window> {
    let window = Window {
        center: decimal(center)?,
        width: decimal(width)?,
    };
    match window.width > 0.0 {
        true => Ok(window),
        false => Err(Refusal(400, "a window has a width")),
    }
}

fn size(text: &str) -> Outcome<u32> {
    let size = number(text)?;
    match (1..=16_384).contains(&size) {
        true => Ok(size),
        false => Err(Refusal(400, "this is not a size")),
    }
}

async fn rendered(
    asked: &Asked,
    account: AccountId,
    files: Vec<StoredFile>,
    frame: u32,
    accepted: &[Accepted],
) -> Outcome<Response<Answer>> {
    let look = Look::of_rendered(asked)?;
    let kinds = accepted.iter().filter(|a| !a.multipart);
    let kind = match accepted.is_empty() {
        true => Some("image/jpeg"),
        false => kinds
            .filter_map(|a| match a.media.as_str() {
                "image/png" => Some("image/png"),
                "image/jpeg" | "image/*" | "*/*" => Some("image/jpeg"),
                _ => None,
            })
            .next(),
    };
    draw(
        asked,
        account,
        files,
        frame,
        look,
        kind.ok_or(NOT_ACCEPTABLE)?,
    )
    .await
}

async fn draw(
    asked: &Asked,
    account: AccountId,
    mut files: Vec<StoredFile>,
    frame: u32,
    look: Look,
    kind: &'static str,
) -> Outcome<Response<Answer>> {
    let file = files.swap_remove(0);
    let frame = frame.checked_sub(1).ok_or(NOT_THERE)?;
    let made = asked.site.on_thread(move |s| {
        if !file.has_pixels {
            return Err(NOT_ACCEPTABLE);
        }
        let frame = FrameRef {
            path: file.path,
            frame,
        };
        let loaded = load(&s.source, &frame).ok_or(Refusal(406, "this cannot be drawn"))?;
        let mut picture = shown(&loaded, look.window);
        if let Some(within) = look.within {
            picture = picture.within(within);
        }
        let bytes = match kind {
            "image/png" => picture.png(),
            _ => picture.jpeg(),
        };
        s.keep(account, bytes.ok_or(FAILED)?)
    });
    Ok(whole(kind, made.await?))
}

/// PS3.18 9: one object by its three UIDs.
pub(crate) async fn wado_uri(asked: &Asked, account: Account) -> Outcome<Response<Answer>> {
    let mut place = [None, None, None];
    let (mut kind, mut frame, mut look) = (None, 1, Look::default());
    let (mut center, mut width) = (None, None);
    let (mut rows, mut columns) = (16_384, 16_384);
    let mut syntax = None;
    let mut asks = false;
    for (name, value) in parse::query(&asked.parts.uri)? {
        match name.as_str() {
            "requestType" => asks = value == "WADO",
            "studyUID" => place[0] = Some(uid(&value)?.to_owned()),
            "seriesUID" => place[1] = Some(uid(&value)?.to_owned()),
            "objectUID" => place[2] = Some(uid(&value)?.to_owned()),
            "contentType" => kind = Some(value.to_ascii_lowercase()),
            "transferSyntax" => syntax = Some(uid(&value)?.to_owned()),
            "frameNumber" => frame = number(&value)?,
            "windowCenter" => center = Some(value),
            "windowWidth" => width = Some(value),
            "rows" => rows = size(&value)?,
            "columns" => columns = size(&value)?,
            _ => return Err(Refusal(400, "this condition is not known here")),
        }
    }
    let [Some(study), Some(series), Some(instance)] = place else {
        return Err(Refusal(400, "a UID is missing"));
    };
    if !asks {
        return Err(Refusal(400, "only requestType=WADO is known"));
    }
    look.window = match (center, width) {
        (Some(c), Some(w)) => Some((window(&c, &w)?, VoiFunction::Linear)),
        (None, None) => None,
        _ => return Err(Refusal(400, "a window has a centre and a width")),
    };
    look.within = Some([columns, rows]);
    let place = Place {
        study,
        series: Some(series),
        instance: Some(instance),
    };
    let first = kind.as_deref().unwrap_or("image/jpeg").split(',').next();
    let first = first.unwrap_or_default().trim().to_owned();
    if first == "application/dicom" && !account.files {
        return Err(NO_FILES);
    }
    let own = account.clone();
    let files = asked.site.on_thread(move |s| place.files(s, &own)).await?;
    let study = Some(files[0].study);
    let out = match first.as_str() {
        "application/dicom" => {
            let stored = files[0].transfer_syntax_uid.clone();
            let as_it_is = syntax.as_deref().unwrap_or(EXPLICIT) == stored;
            if !as_it_is && syntax.is_some_and(|s| s != EXPLICIT) {
                return Err(NOT_ACCEPTABLE);
            }
            let (site, permit) = (asked.site.clone(), asked.site.long(account.id).await?);
            let body = pieces(
                move |out| {
                    let out = &mut site.watched(account.id, files[0].study, true, out);
                    let made = match as_it_is {
                        true => None,
                        false => explicit(&site, account.id, &files[0])?,
                    };
                    match made {
                        Some(kept) => out.write_all(&kept.bytes),
                        None => copy(&mut File::open(&files[0].path)?, out),
                    }
                },
                permit,
            );
            answer_with("application/dicom", body)
        }
        "image/png" => draw(asked, account.id, files, frame, look, "image/png").await?,
        "image/jpeg" | "image/jpg" | "" | "*/*" | "image/*" => {
            draw(asked, account.id, files, frame, look, "image/jpeg").await?
        }
        _ => return Err(NOT_ACCEPTABLE),
    };
    asked.log(&account, Action::WebRetrieve, study).await;
    Ok(out)
}
