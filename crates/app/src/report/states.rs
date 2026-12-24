//! Which studies have a draft or a finished report, for the study list. The library does not
//! know of drafts, and does not say which documents are reports.

use std::collections::{BTreeSet, HashMap};
use viewer_library::{StudyId, StudyRow};

#[derive(Default)]
pub struct States {
    /// Study Instance UIDs of studies with something that is not finished.
    pub drafts: BTreeSet<String>,
    /// With the number of images when it was found out. Another number means other files.
    known: HashMap<StudyId, (u32, bool)>,
    unknown: BTreeSet<(StudyId, u32)>,
    asked: BTreeSet<(StudyId, u32)>,
}

impl States {
    /// Empty when there is no report. A study that nobody has looked at yet is looked at soon.
    pub fn of(&mut self, row: &StudyRow) -> &'static str {
        let uid = row.study_instance_uid.as_ref();
        let draft = uid.is_some_and(|uid| self.drafts.contains(uid));
        // Reports in a PDF have this modality.
        let possible = row.modalities.iter().any(|m| m == "DOC");
        let key = (row.id, row.image_count);
        let finished = possible
            && match self.known.get(&row.id) {
                Some((images, finished)) if *images == row.image_count => *finished,
                old => {
                    if !self.asked.contains(&key) {
                        self.unknown.insert(key);
                    }
                    old.is_some_and(|o| o.1)
                }
            };
        match (draft, finished) {
            (false, false) => "",
            (true, false) => "Draft",
            (false, true) => "Finished",
            (true, true) => "New draft",
        }
    }

    pub fn take_unknown(&mut self) -> Vec<(StudyId, u32)> {
        let unknown = std::mem::take(&mut self.unknown);
        self.asked.extend(&unknown);
        unknown.into_iter().collect()
    }

    pub fn learn(&mut self, study: StudyId, images: u32, finished: bool) {
        self.asked.remove(&(study, images));
        self.known.insert(study, (images, finished));
    }

    /// The list has the old number of images for a moment.
    pub fn finished(&mut self, study: StudyId) {
        let images = self.known.get(&study).map_or(0, |k| k.0);
        self.known.insert(study, (images, true));
    }
}
