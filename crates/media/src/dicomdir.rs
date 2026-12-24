//! Writes a DICOMDIR (PS3.3 Annex F, PS3.10).

use std::collections::{BTreeMap, HashMap};

use dicom_core::value::{PrimitiveValue, Value};
use dicom_core::{DataElement, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_encoding::text::SpecificCharacterSet;
use dicom_transfer_syntax_registry::entries;
use viewer_dicom_core::DicomFile;
use viewer_dicom_core::bounded::ITEM;

use crate::error::{Error, Result};
use crate::record::{Change, Maker, Obj, Shared, complete, fit, mark, no_id, text};
use crate::wire;

/// The File-set ID, also the name of the volume. It says nothing about the
/// content on purpose.
pub(crate) const FILE_SET_ID: &str = "DICOM";
/// Position in a record of the offset of the next one and of the lower level:
/// both come first, in this order, with the flag between them.
const NEXT: usize = 8;
const LOWER: usize = NEXT + 4 + 10 + 8;
/// A number with seven digits is part of every name.
const MOST: usize = 9_999_999;

struct Leaf {
    number: i64,
    record: Obj,
}

struct Series {
    record: Obj,
    made_up: Vec<Tag>,
    leaves: Vec<Leaf>,
}

struct Study {
    record: Obj,
    made_up: Vec<Tag>,
    series: Vec<Series>,
}

struct Patient {
    id: String,
    record: Obj,
    studies: Vec<Study>,
}

/// Where a file goes: the numbers of patient, study, series and file.
pub(crate) type Place = [usize; 4];

/// The File ID of a place: names of eight characters that say nothing.
pub(crate) fn file_id(place: Place) -> [String; 5] {
    let [p, s, r, i] = place.map(|n| n + 1);
    [
        "DICOM".into(),
        format!("P{p:07}"),
        format!("S{s:07}"),
        format!("R{r:07}"),
        format!("I{i:07}"),
    ]
}

/// Collects the records of a file set.
#[derive(Default)]
pub(crate) struct Builder {
    patients: Vec<Patient>,
    by_patient: HashMap<(String, String), usize>,
    by_study: HashMap<(usize, String), usize>,
    by_series: HashMap<(usize, usize, String), usize>,
    /// How many patients have an ID.
    ids: HashMap<String, usize>,
}

/// What was added for one file.
pub(crate) struct Added {
    pub place: Place,
    pub changes: Vec<(Tag, Change)>,
}

impl Builder {
    /// Add the records for a file that is an object with these UIDs.
    pub fn add(
        &mut self,
        file: &DicomFile,
        kind: &'static str,
        class: &str,
        instance: &str,
        syntax: &str,
    ) -> Result<Added> {
        let source = file.data_set();
        let mut changes = Vec::new();
        let patient = self.patient(source, &mut changes);
        let study = self.study(patient, source, &mut changes)?;
        let series = self.series(patient, study, source, &mut changes)?;
        let place = &mut self.patients[patient].studies[study];
        let day = text(&place.record, tags::STUDY_DATE);
        let leaves = &mut place.series[series].leaves;
        let at = [patient, study, series, leaves.len()];
        if at.iter().any(|n| *n >= MOST) {
            return Err(Error::Limit("there are too many files for one file set"));
        }
        let mut maker = Maker::new(source, kind);
        maker.leaf(kind, &day, leaves.len() + 1);
        for (tag, vr, value) in [
            (tags::REFERENCED_FILE_ID, VR::CS, &*file_id(at).join("\\")),
            (tags::REFERENCED_SOP_CLASS_UID_IN_FILE, VR::UI, class),
            (tags::REFERENCED_SOP_INSTANCE_UID_IN_FILE, VR::UI, instance),
            (tags::REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE, VR::UI, syntax),
        ] {
            maker.set(tag, vr, value);
        }
        let made_up = maker.changes.iter().filter(|c| c.1 == Change::Replaced);
        let made_up: Vec<_> = made_up.map(|c| c.0).collect();
        mark(&mut maker.record, &made_up);
        let number = text(&maker.record, tags::INSTANCE_NUMBER);
        changes.extend(maker.changes);
        leaves.push(Leaf {
            number: number.parse().unwrap_or(i64::MAX),
            record: maker.record,
        });
        Ok(Added { place: at, changes })
    }

    fn patient(&mut self, source: &Obj, changes: &mut Vec<(Tag, Change)>) -> usize {
        let id = fit(VR::LO, &text(source, tags::PATIENT_ID)).unwrap_or_default();
        let name = text(source, tags::PATIENT_NAME);
        // Two ways to write the same name.
        let name = name.trim_end_matches(['^', '=', ' ']).to_uppercase();
        let next = self.patients.len();
        // The same ID without a name is no contradiction.
        let index = match self.by_patient.get(&(id.clone(), name.clone())) {
            Some(index) => *index,
            None if id.is_empty() => next,
            None if name.is_empty() => self.ids.get(&id).copied().unwrap_or(next),
            None => {
                let nameless = self.by_patient.remove(&(id.clone(), String::new()));
                nameless.unwrap_or(next)
            }
        };
        // Without a name only for a patient that has none yet.
        if index == next || !name.is_empty() {
            self.by_patient.insert((id.clone(), name), index);
        }
        if index < next {
            let record = &mut self.patients[index].record;
            complete(Shared::Patient, source, record, &mut Vec::new());
            // The ID is replaced for every file of this patient.
            if self.patients[index].id != id {
                changes.push((tags::PATIENT_ID, Change::Replaced));
            } else if id != text(source, tags::PATIENT_ID) {
                changes.push((tags::PATIENT_ID, Change::Adjusted));
            }
            return index;
        }
        let mut maker = Maker::new(source, "PATIENT");
        maker.patient();
        // The profile demands an ID for each patient that no other has. The
        // same ID with another name can be a mistake or another person.
        let mut unique = id.clone();
        let mut n = 1;
        while unique.is_empty() || self.ids.contains_key(&unique) {
            n += 1;
            unique = match id.is_empty() {
                true => no_id(next + n - 1),
                false => {
                    let start: String = id.chars().take(56).collect();
                    format!("{start}#{n}")
                }
            };
        }
        self.ids.insert(unique.clone(), next);
        if unique != id {
            maker.replace(tags::PATIENT_ID, VR::LO, &unique);
            // Another one is still the ID in the file, with a number behind it.
            if id.is_empty() {
                mark(&mut maker.record, &[tags::PATIENT_ID]);
            }
        } else {
            maker.text(tags::PATIENT_ID, VR::LO);
            maker.set(tags::PATIENT_ID, VR::LO, &unique);
        }
        changes.append(&mut maker.changes);
        self.patients.push(Patient {
            id: unique,
            record: maker.record,
            studies: Vec::new(),
        });
        next
    }

    fn study(
        &mut self,
        patient: usize,
        source: &Obj,
        changes: &mut Vec<(Tag, Change)>,
    ) -> Result<usize> {
        let uid = fit(VR::UI, &text(source, tags::STUDY_INSTANCE_UID));
        // As the library tells studies apart that have no UID.
        let key = uid.clone().unwrap_or_else(|| {
            [
                tags::STUDY_DATE,
                tags::ACCESSION_NUMBER,
                tags::STUDY_DESCRIPTION,
            ]
            .map(|t| text(source, t))
            .join("\u{1f}")
        });
        let studies = &mut self.patients[patient].studies;
        let next = studies.len();
        let index = *self.by_study.entry((patient, key)).or_insert(next);
        if index == next {
            let mut maker = Maker::new(source, "STUDY");
            maker.study(next + 1);
            let made_up = maker.made_up();
            match &uid {
                Some(uid) => maker.set(tags::STUDY_INSTANCE_UID, VR::UI, uid),
                None => maker.set(tags::STUDY_INSTANCE_UID, VR::UI, &new_uid()?),
            }
            changes.append(&mut maker.changes);
            studies.push(Study {
                record: maker.record,
                made_up,
                series: Vec::new(),
            });
        } else {
            let Study {
                record, made_up, ..
            } = &mut studies[index];
            complete(Shared::Study, source, record, made_up);
        }
        if uid.is_none() {
            changes.push((tags::STUDY_INSTANCE_UID, Change::Replaced));
        }
        Ok(index)
    }

    fn series(
        &mut self,
        patient: usize,
        study: usize,
        source: &Obj,
        changes: &mut Vec<(Tag, Change)>,
    ) -> Result<usize> {
        let uid = fit(VR::UI, &text(source, tags::SERIES_INSTANCE_UID));
        let key = uid.clone().unwrap_or_else(|| {
            [
                tags::MODALITY,
                tags::SERIES_NUMBER,
                tags::SERIES_DESCRIPTION,
            ]
            .map(|t| text(source, t))
            .join("\u{1f}")
        });
        let series = &mut self.patients[patient].studies[study].series;
        let next = series.len();
        let index = *self.by_series.entry((patient, study, key)).or_insert(next);
        if index == next {
            let mut maker = Maker::new(source, "SERIES");
            maker.series(next + 1);
            let made_up = maker.made_up();
            match &uid {
                Some(uid) => maker.set(tags::SERIES_INSTANCE_UID, VR::UI, uid),
                None => maker.set(tags::SERIES_INSTANCE_UID, VR::UI, &new_uid()?),
            }
            changes.append(&mut maker.changes);
            series.push(Series {
                record: maker.record,
                made_up,
                leaves: Vec::new(),
            });
        } else {
            let Series {
                record, made_up, ..
            } = &mut series[index];
            complete(Shared::Series, source, record, made_up);
        }
        if uid.is_none() {
            changes.push((tags::SERIES_INSTANCE_UID, Change::Replaced));
        }
        Ok(index)
    }

    /// Patients, studies and series.
    pub fn counts(&self) -> [u64; 3] {
        let studies = || self.patients.iter().flat_map(|p| &p.studies);
        let series = studies().map(|s| s.series.len() as u64).sum();
        [self.patients.len() as u64, studies().count() as u64, series]
    }

    /// The whole DICOMDIR.
    pub fn finish(mut self) -> Result<Vec<u8>> {
        let mut list = List::default();
        let mut patients = Vec::new();
        for patient in &mut self.patients {
            let at = list.push(&mut patient.record)?;
            patients.push(at);
            let mut studies = Vec::new();
            for study in &mut patient.studies {
                mark(&mut study.record, &study.made_up);
                let at = list.push(&mut study.record)?;
                studies.push(at);
                let mut all = Vec::new();
                for series in &mut study.series {
                    mark(&mut series.record, &series.made_up);
                    let at = list.push(&mut series.record)?;
                    all.push(at);
                    series.leaves.sort_by_key(|l| l.number);
                    let leaves = &mut series.leaves;
                    let leaves: Result<Vec<_>> = leaves
                        .iter_mut()
                        .map(|l| list.push(&mut l.record))
                        .collect();
                    list.link(Some(at), &leaves?);
                }
                list.link(Some(at), &all);
            }
            list.link(Some(at), &studies);
        }
        list.link(None, &patients);
        list.finish(&patients)
    }
}

#[derive(Default)]
struct List {
    records: Vec<Vec<u8>>,
    next: BTreeMap<usize, usize>,
    lower: BTreeMap<usize, usize>,
}

impl List {
    fn push(&mut self, record: &mut Obj) -> Result<usize> {
        self.records.push(encode(record)?);
        Ok(self.records.len() - 1)
    }

    fn link(&mut self, parent: Option<usize>, children: &[usize]) {
        if let (Some(parent), Some(first)) = (parent, children.first()) {
            self.lower.insert(parent, *first);
        }
        self.next.extend(children.windows(2).map(|w| (w[0], w[1])));
    }

    fn finish(mut self, roots: &[usize]) -> Result<Vec<u8>> {
        let mut out = wire::new_head(wire::DICOMDIR_CLASS, &new_uid()?, wire::EXPLICIT_LE);
        // The two offsets, the flag and the header of the sequence.
        let id = FILE_SET_ID.len().next_multiple_of(2) + 8;
        let mut at = (out.len() + id + 12 + 12 + 10 + 12) as u64;
        let first = at;
        let mut offsets = Vec::with_capacity(self.records.len());
        for record in &self.records {
            offsets.push(at);
            at += 8 + record.len() as u64;
        }
        if at >= u64::from(u32::MAX) {
            return Err(Error::Limit("there are too many files for one DICOMDIR"));
        }
        let offset = |i: Option<&usize>| i.map_or(0, |i| offsets[*i] as u32).to_le_bytes();
        for (i, record) in self.records.iter_mut().enumerate() {
            record[NEXT..NEXT + 4].copy_from_slice(&offset(self.next.get(&i)));
            record[LOWER..LOWER + 4].copy_from_slice(&offset(self.lower.get(&i)));
        }
        wire::put(&mut out, tags::FILE_SET_ID, *b"CS", FILE_SET_ID.as_bytes());
        for (tag, root) in [
            (
                tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
                roots.first(),
            ),
            (
                tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
                roots.last(),
            ),
        ] {
            wire::put(&mut out, tag, *b"UL", &offset(root));
        }
        wire::put(&mut out, tags::FILE_SET_CONSISTENCY_FLAG, *b"US", &[0, 0]);
        let sequence = tags::DIRECTORY_RECORD_SEQUENCE;
        wire::put_header(&mut out, sequence, *b"SQ", (at - first) as u32);
        debug_assert_eq!(out.len() as u64, first);
        for record in self.records {
            wire::put_header(&mut out, ITEM, *b"  ", record.len() as u32);
            out.extend(record);
        }
        Ok(out)
    }
}

/// Encode a record with the smallest character set that has all its text.
fn encode(record: &mut Obj) -> Result<Vec<u8>> {
    let mut highest = 0;
    look(record, &mut highest);
    let (name, set) = match highest {
        0..=0x7E => (None, SpecificCharacterSet::ISO_IR_6),
        0xA0..=0xFF => (Some("ISO_IR 100"), SpecificCharacterSet::ISO_IR_100),
        _ => (Some("ISO_IR 192"), SpecificCharacterSet::ISO_IR_192),
    };
    if let Some(name) = name {
        record.put(DataElement::new(
            tags::SPECIFIC_CHARACTER_SET,
            VR::CS,
            PrimitiveValue::from(name),
        ));
    }
    let syntax = entries::EXPLICIT_VR_LITTLE_ENDIAN.erased();
    let mut out = Vec::new();
    record
        .write_dataset_with_ts_cs(&mut out, &syntax, set)
        .map_err(|_| Error::Limit("a value cannot be written into the DICOMDIR"))?;
    Ok(out)
}

/// The highest character. Control characters above ASCII count as Unicode.
fn look(record: &Obj, highest: &mut u32) {
    let mut see = |s: &str| {
        let codes = s.chars().map(|c| match u32::from(c) {
            0x7F..=0x9F => 0x100,
            c => c,
        });
        *highest = codes.fold(*highest, u32::max);
    };
    for element in record.iter() {
        match element.value() {
            Value::Primitive(PrimitiveValue::Str(s)) => see(s),
            Value::Primitive(PrimitiveValue::Strs(all)) => all.iter().for_each(|s| see(s)),
            _ => {}
        }
    }
    for item in record.iter().filter_map(|e| e.items()).flatten() {
        look(item, highest);
    }
}

pub(crate) fn new_uid() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    // A random UUID, PS3.5 B.2.
    bytes[6] = bytes[6] & 0x0F | 0x40;
    bytes[8] = bytes[8] & 0x3F | 0x80;
    Ok(format!("2.25.{}", u128::from_be_bytes(bytes)))
}
