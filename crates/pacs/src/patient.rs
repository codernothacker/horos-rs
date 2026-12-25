//! Whether a study on a node is of the patient that somebody looks at.
//!
//! Nothing here joins studies: a study that is fetched is sorted in by the library, by its own
//! rules. This only says how sure it is before that.

use std::fmt;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use viewer_library::{StudyId, StudyRow, display_name};

use crate::error::{Error, Result};
use crate::query::{StudyResult, StudySearch};

/// The patient whose studies are looked for, as in the library.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PatientKey {
    /// `Family^Given`.
    pub name: String,
    pub id: String,
    /// `YYYYMMDD`, or empty.
    pub birth_date: String,
}

impl fmt::Debug for PatientKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PatientKey { .. }")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agreement {
    Same,
    /// One side, or both, does not say it.
    Missing,
    Different,
}

/// What a study has in common with the patient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatientMatch {
    pub id: Agreement,
    pub name: Agreement,
    pub birth_date: Agreement,
}

impl PatientMatch {
    /// ID, name and birth date are the same.
    pub fn is_sure(self) -> bool {
        [self.id, self.name, self.birth_date] == [Agreement::Same; 3]
    }

    /// Worth being shown, with [`Self::doubts`]: the ID is the same, or name and birth date are.
    pub fn is_plausible(self) -> bool {
        self.id == Agreement::Same || [self.name, self.birth_date] == [Agreement::Same; 2]
    }

    /// For two studies with the same Study Instance UID, which nearly always are the same one.
    /// A name or birth date that was corrected on one side changes nothing about that, but what
    /// has less than two of the three in common may be somebody else.
    pub fn is_same_study(self) -> bool {
        let all = [self.id, self.name, self.birth_date];
        !all.contains(&Agreement::Different) || self.common() >= 2
    }

    fn common(self) -> usize {
        let all = [self.id, self.name, self.birth_date];
        all.iter().filter(|a| **a == Agreement::Same).count()
    }

    /// Why it is not sure. Without values.
    pub fn doubts(self) -> Vec<&'static str> {
        use Agreement::{Different, Missing};
        let mut out = Vec::new();
        for (is, missing, different) in [
            (self.id, "a patient ID is missing", "another patient ID"),
            (self.name, "a name is missing", "another name"),
            (
                self.birth_date,
                "a birth date is missing",
                "another birth date",
            ),
        ] {
            match is {
                Missing => out.push(missing),
                Different => out.push(different),
                Agreement::Same => {}
            }
        }
        out
    }
}

/// Without case, accents and width, one space between the words.
fn fold(text: &str) -> String {
    let plain = text.nfkd().filter(|c| !is_combining_mark(*c));
    let lower: String = plain.flat_map(char::to_lowercase).collect();
    let words = lower.split(|c: char| c.is_whitespace() || matches!(c, '^' | ',' | '-' | '\0'));
    let words: Vec<_> = words.filter(|w| !w.is_empty()).collect();
    words.join(" ")
}

fn compared(a: &str, b: &str) -> Agreement {
    match () {
        _ if a.is_empty() || b.is_empty() => Agreement::Missing,
        _ if a == b => Agreement::Same,
        _ => Agreement::Different,
    }
}

/// Nothing in it may count as a wildcard, beyond one letter.
fn exact(text: &str) -> String {
    text.replace('*', "?")
}

impl PatientKey {
    /// Without both an ID, and name and birth date, nobody can be found.
    pub fn can_be_found(&self) -> bool {
        let filled = |s: &str| !fold(s).is_empty();
        filled(&self.id) || (filled(&self.name) && self.birth_date.trim().len() == 8)
    }

    /// Of a study on a node.
    pub fn of(study: &StudyResult) -> Self {
        Self {
            name: study.patient_name.clone(),
            id: study.patient_id.clone(),
            birth_date: study.patient_birth_date.clone(),
        }
    }

    pub fn matching(&self, study: &StudyResult) -> PatientMatch {
        self.compare(&Self::of(study))
    }

    fn compare(&self, other: &Self) -> PatientMatch {
        // An ID can have signs that are left out of names.
        let id = |s: &str| {
            let plain = s.nfkc().flat_map(char::to_lowercase);
            let plain: String = plain.collect();
            plain.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let name = |s: &str| fold(&display_name(s));
        PatientMatch {
            id: compared(&id(&self.id), &id(&other.id)),
            name: compared(&name(&self.name), &name(&other.name)),
            birth_date: compared(self.birth_date.trim(), other.birth_date.trim()),
        }
    }

    /// By the ID, as that is what archives look up well. Without one by name and birth date.
    pub(crate) fn search(&self, limit: Option<u32>) -> Result<StudySearch> {
        if !self.can_be_found() {
            return Err(Error::Invalid(
                "a patient without an ID, or a name and birth date, cannot be searched",
            ));
        }
        let mut search = StudySearch {
            limit,
            ..StudySearch::default()
        };
        if fold(&self.id).is_empty() {
            let family = self.name.split(['^', '=']).next().unwrap_or_default();
            search.patient_name = exact(family);
            search.birth_date = Some(self.birth_date.trim().to_owned());
        } else {
            search.patient_id = exact(&self.id);
        }
        Ok(search)
    }
}

/// A study of the library with the UID that is looked for.
#[derive(Clone, Debug)]
pub struct Filed {
    pub study: StudyId,
    pub images: u32,
    pub patient: PatientKey,
}

impl From<&StudyRow> for Filed {
    fn from(row: &StudyRow) -> Self {
        Self {
            study: row.id,
            images: row.image_count,
            patient: PatientKey {
                name: row.patient_name.clone(),
                id: row.patient_id.clone(),
                birth_date: row.patient_birth_date.clone(),
            },
        }
    }
}

/// What the library has under one Study Instance UID, for one patient.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Copies {
    pub own: Option<StudyId>,
    pub images: u32,
    /// The library has another name, ID or birth date for it.
    pub differs: bool,
    /// Somebody else has the same UID there.
    pub other_patient: bool,
}

impl Copies {
    /// `filed` are all with the UID. Without a patient it is the one with the most images.
    pub fn of(filed: &[Filed], patient: Option<&PatientKey>) -> Self {
        let compared = filed.iter().map(|f| {
            let same = [Agreement::Same; 3];
            let [id, name, birth_date] = same;
            let as_asked = PatientMatch {
                id,
                name,
                birth_date,
            };
            (f, patient.map_or(as_asked, |p| p.compare(&f.patient)))
        });
        let (own, others): (Vec<_>, Vec<_>) = compared.partition(|(_, m)| m.is_same_study());
        let best = own.iter().max_by_key(|(f, m)| (m.common(), f.images));
        Self {
            own: best.map(|(f, _)| f.study),
            images: best.map_or(0, |(f, _)| f.images),
            differs: best
                .is_some_and(|(_, m)| [m.id, m.name, m.birth_date].contains(&Agreement::Different)),
            other_patient: !others.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Agreement::*;

    fn study(name: &str, id: &str, born: &str) -> StudyResult {
        StudyResult {
            study_instance_uid: "1.2".into(),
            patient_name: name.into(),
            patient_id: id.into(),
            patient_birth_date: born.into(),
            patient_sex: String::new(),
            study_date: String::new(),
            study_time: String::new(),
            study_id: String::new(),
            description: String::new(),
            accession_number: String::new(),
            modalities: Vec::new(),
            referring_physician: String::new(),
            institution: String::new(),
            series_count: None,
            image_count: None,
            local: None,
            other_patient: false,
        }
    }

    fn key(name: &str, id: &str, born: &str) -> PatientKey {
        PatientKey {
            name: name.into(),
            id: id.into(),
            birth_date: born.into(),
        }
    }

    #[test]
    fn only_the_same_id_name_and_birth_date_are_sure() {
        let who = key("Müller^Anna", "A-77", "19700131");
        let is = |name, id, born| {
            let m = who.matching(&study(name, id, born));
            ([m.id, m.name, m.birth_date], m.is_sure(), m.is_plausible())
        };
        for same in [
            "Müller^Anna",
            "MULLER^ANNA^^^",
            "muller^anna",
            "Müller^Anna=",
        ] {
            assert_eq!(is(same, " a-77 ", "19700131"), ([Same; 3], true, true));
        }
        // The ID of another hospital, or somebody else with this ID.
        let other = is("Müller^Anna", "77", "19700131");
        assert_eq!(other, ([Different, Same, Same], false, true));
        let other = is("Smith^Bob", "A-77", "19500101");
        assert_eq!(other, ([Same, Different, Different], false, true));
        let silent = is("Müller^Anna", "A-77", "");
        assert_eq!(silent, ([Same, Same, Missing], false, true));
        // Not even worth showing.
        for (name, id, born) in [
            ("Müller^Anna", "78", "19700201"),
            ("Müller^Anna", "", ""),
            ("Smith^Bob", "78", "19700131"),
            ("", "", ""),
        ] {
            assert!(!is(name, id, born).2);
        }
        assert_eq!(who.matching(&study("", "78", "")).doubts().len(), 3);
        // A7-7 is not A-77.
        assert_eq!(is("Müller^Anna", "A7-7", "19700131").0[0], Different);
    }

    #[test]
    fn nobody_is_searched_without_something_to_go_by() {
        assert!(key("Doe^John", "", "").search(None).is_err());
        assert!(key("", "  ", "19700131").search(None).is_err());
        assert!(key("^", "-", "1970").search(None).is_err());
        // Two patients without an ID have not the same one.
        let nobody = key("Doe^John", "", "19700131");
        let m = nobody.matching(&study("Doe^John", "", "19700131"));
        assert_eq!(
            (m.id, m.is_sure(), m.is_plausible()),
            (Missing, false, true)
        );
        let by_name = nobody.search(Some(9)).unwrap();
        assert_eq!(by_name.patient_name, "Doe");
        assert_eq!(by_name.birth_date.as_deref(), Some("19700131"));
        // Signs in an ID do not widen the search.
        let odd = key("Doe^John", "7*", "").search(None).unwrap();
        assert_eq!(
            (odd.patient_id.as_str(), odd.is_everything()),
            ("7?", false)
        );
        assert_eq!(format!("{nobody:?}"), "PatientKey { .. }");
    }

    #[test]
    fn the_copy_of_this_patient_is_found_among_those_with_one_uid() {
        let filed = |n: i64, images, name, id, born| Filed {
            study: StudyId(n),
            images,
            patient: key(name, id, born),
        };
        let who = key("Doe^Jane", "7", "19700131");
        let all = [
            filed(1, 90, "Roe^Richard", "8", "19500101"),
            // A birth date that somebody has corrected.
            filed(2, 50, "Doe^Jane", "7", "19700113"),
            filed(3, 5, "DOE^JANE", "7", "19700131"),
        ];
        let of = |list: &[Filed]| {
            let c = Copies::of(list, Some(&who));
            (c.own.map(|s| s.0), c.images, c.differs, c.other_patient)
        };
        assert_eq!(of(&all), (Some(3), 5, false, true));
        assert_eq!(of(&all[1..2]), (Some(2), 50, true, false));
        assert_eq!(of(&all[..1]), (None, 0, false, true));
        assert_eq!(of(&[]), (None, 0, false, false));
        // An ID alone can be that of another hospital.
        assert_eq!(of(&[filed(4, 1, "Roe^Richard", "7", "")]).0, None);
        // Nothing is said about it.
        assert_eq!(of(&[filed(5, 1, "", "", "")]).0, Some(5));
        assert_eq!(Copies::of(&all, None).own, Some(StudyId(1)));
    }
}
