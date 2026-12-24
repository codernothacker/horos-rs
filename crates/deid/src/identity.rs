//! For objects that another crate makes anew for the copies, such as measurements on the
//! copied images. They have to fit the copies, and say no more than those.

use std::collections::HashSet;

use dicom_core::header::Header;
use dicom_core::value::Value as DicomValue;
use dicom_core::{Tag, VR};
use dicom_dictionary_std::tags;
use viewer_dicom_core::DicomFile;
use viewer_dicom_core::dicom_object::InMemDicomObject;

use crate::clean::{patient_key, put};
use crate::data::{self, Element, Value, dictionary_vr, is_text, trim};
use crate::dates;
use crate::error::{Error, Result};
use crate::known::{self, Known, is_harmless};
use crate::mapping::Patient;
use crate::profile::Dates;
use crate::session::{Copy, Report, Session, Source, uid_text};

/// Names, numbers and the birth date in the sources of one patient. This is identifying
/// data, so it is in no output.
pub struct Identity {
    known: Known,
    /// The same names without their encoding, in lower case, and also the short ones.
    words: HashSet<String>,
    patient: Patient,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Identity(..)")
    }
}

impl Identity {
    /// Adds what stands in another file of the same patient.
    pub fn add(&mut self, source: &[u8]) -> Result<()> {
        let mut inflated = Vec::new();
        let source_read = Source::read(source, &mut inflated)?;
        self.known.merge(source_read.known);
        // Not every file that can be copied can be decoded. Then the bytes have to do.
        if let Ok(file) = DicomFile::from_bytes(source) {
            collect(file.data_set(), &mut self.words);
        }
        Ok(())
    }

    /// Whether the text repeats something that identifies somebody. Upper and lower case
    /// are the same. Names of two letters count only as whole words.
    pub fn is_in(&self, text: &str) -> bool {
        if self.known.is_in(text.as_bytes(), 3) {
            return true;
        }
        let text = text.to_lowercase();
        let words: HashSet<&str> = text.split(|c: char| !c.is_alphanumeric()).collect();
        self.words.iter().any(|word| {
            let mut letters = word.chars();
            match (letters.next(), letters.next(), letters.next()) {
                (Some(_), Some(_), Some(_)) => text.contains(word.as_str()),
                // Scripts without upper case do not put spaces between words either.
                _ if word.chars().all(|c| !c.is_ascii() && has_no_case(c)) => {
                    text.contains(word.as_str())
                }
                (Some(_), Some(_), None) => words.contains(word.as_str()),
                // The initial of a second name.
                _ => false,
            }
        })
    }
}

fn has_no_case(c: char) -> bool {
    c.is_alphabetic() && c.to_uppercase().eq([c]) && c.to_lowercase().eq([c])
}

fn collect(set: &InMemDicomObject, words: &mut HashSet<String>) {
    for e in set {
        if let DicomValue::Sequence(items) = e.value() {
            items.items().iter().for_each(|i| collect(i, words));
            continue;
        }
        let whole = known::is_whole(e.tag());
        if !whole && e.vr() != VR::PN {
            continue;
        }
        let Ok(text) = e.to_str() else {
            continue;
        };
        let separator = |c: char| {
            c == '\\' || c.is_control() || !whole && matches!(c, '^' | '=' | ' ' | ',' | '.')
        };
        let parts = text.split(separator).map(|p| p.trim().to_lowercase());
        words.extend(parts.filter(|p| !p.is_empty()));
    }
}

impl Session {
    /// What identifies the patient of a source file, and how the copies call them.
    pub fn identity(&mut self, source: &[u8]) -> Result<Identity> {
        let mut inflated = Vec::new();
        let set = Source::read(source, &mut inflated)?.set;
        let mut out = Identity {
            known: Known::default(),
            words: HashSet::new(),
            patient: self.mapping.patient(patient_key(&set))?,
        };
        out.add(source)?;
        Ok(out)
    }

    /// The UID that stands for this one in all copies: the same one if the profile keeps
    /// UIDs.
    pub fn uid(&mut self, original: &str) -> Result<String> {
        if self.profile.retain_uids {
            return Ok(original.to_owned());
        }
        self.mapping.uid(trim(original.as_bytes()))
    }

    /// A date and time (`YYYYMMDD`, `HHMMSS`) as the profile wants them in the copies. For
    /// attributes that cannot be left out: a removed or damaged one becomes a made-up one.
    pub fn date_and_time(&self, identity: &Identity, date: &str, time: &str) -> [String; 2] {
        let date = match self.profile.dates {
            Dates::Remove => None,
            Dates::Shift => dates::shift_date(date, identity.patient.shift_days),
            Dates::Keep => dates::is_date(date).then(|| date.to_owned()),
        };
        let kept = date.filter(|_| dates::is_time(time));
        kept.map_or_else(
            || ["19000101".into(), "000000".into()],
            |date| [date, time.to_owned()],
        )
    }

    /// Finishes a new object for the copies, after which it may be given away: adds the
    /// attributes that the profile wants in every copy and those that say how it was
    /// de-identified, and searches all of it for what identifies the patient, as in every
    /// other copy.
    ///
    /// The file has to be made from copies, in UTF-8. `own` says of the value of an element
    /// that it names nobody although it can look like it, because it is a fixed word of
    /// that program, or because the program has searched it with [`Identity::is_in`].
    pub fn seal(
        &self,
        file: &[u8],
        identity: &Identity,
        own: &dyn Fn(Tag, &[u8]) -> bool,
    ) -> Result<(Vec<u8>, Report)> {
        let mut inflated = Vec::new();
        let source = Source::read(file, &mut inflated)?;
        let mut set = source.set;
        for (tag, value) in self.profile.replacements() {
            if let Some(vr) = dictionary_vr(tag) {
                put(&mut set, Element::text(tag, vr.relaxed(), value));
            }
        }
        self.state_method(&mut set, false);
        data::sort(&mut set);
        known::verify(
            &set,
            source.syntax,
            &identity.known,
            &self.mapping,
            &self.profile,
            own,
        )?;
        // Header values come from the copies, which were searched with the same rules. New
        // text is in the sequences.
        let new = set.iter().filter(|e| matches!(e.value, Value::Items(_)));
        for e in new.filter(|e| !known::says_method(e.tag)) {
            search(e, identity, own)?;
        }
        let text = |tag| data::find(&set, tag).map_or(String::new(), uid_text);
        let report = Report {
            warnings: Vec::new(),
            sop_class_uid: text(tags::SOP_CLASS_UID),
            sop_instance_uid: text(tags::SOP_INSTANCE_UID),
            transfer_syntax_uid: source.transfer_syntax,
        };
        if report.sop_class_uid.is_empty() {
            return Err(Error::MissingSopClass);
        }
        let copy = Copy {
            set,
            syntax: source.syntax,
            deflated: source.deflated,
            report,
        };
        let mut out = Vec::new();
        copy.write(&mut out)?;
        Ok((out, copy.report))
    }
}

/// As [`known::verify`], for names in UTF-8 and short ones.
fn search(e: &Element, identity: &Identity, own: &dyn Fn(Tag, &[u8]) -> bool) -> Result<()> {
    if let Value::Items(items) = &e.value {
        let mut inner = items.iter().flatten();
        return inner.try_for_each(|e| search(e, identity, own));
    }
    let vr = dictionary_vr(e.tag).map_or(e.vr, |v| v.relaxed());
    let value = trim(e.bytes());
    if !is_text(vr) || vr == VR::CS || own(e.tag, value) || is_harmless(e.tag, vr, value) {
        return Ok(());
    }
    match std::str::from_utf8(value) {
        Ok(text) if !identity.is_in(text) => Ok(()),
        _ => Err(Error::IdentityLeft { tag: e.tag }),
    }
}
