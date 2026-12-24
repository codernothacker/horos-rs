//! ROIs that go along with de-identified copies, for the pages that make them.

use crate::pacs::widgets::{count, hint};
use eframe::egui::Ui;
use viewer_library::StoredFile;
use viewer_roi_store::{RoiCopies, StoredObject, Summary};

/// What the user wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Outlines and values.
    pub along: bool,
    /// Also names, comments and text ROIs.
    pub texts: bool,
}

impl Default for Choice {
    /// Without what somebody typed, as it can name the patient.
    fn default() -> Self {
        Self {
            along: true,
            texts: false,
        }
    }
}

/// The ROIs among all files of a study.
pub fn find(files: &[StoredFile]) -> RoiCopies {
    RoiCopies::find(files.iter().filter_map(|f| {
        Some(StoredObject {
            path: f.path.clone(),
            sop_class_uid: f.sop_class_uid.clone()?,
            sop_instance_uid: f.sop_instance_uid.clone()?,
        })
    }))
}

pub fn options(ui: &mut Ui, choice: &mut Choice) {
    ui.checkbox(
        &mut choice.along,
        "ROIs drawn in this program, if there are any",
    );
    ui.add_enabled(
        choice.along,
        eframe::egui::Checkbox::new(&mut choice.texts, "Their names, comments and text ROIs"),
    );
    if choice.along && choice.texts {
        hint(
            ui,
            "A text with the name, a number or the birth date of the patient is left out. Other \
             ways to name somebody are not found.",
        );
    }
}

/// What becomes of ROIs. For the user, before the copies are made.
pub fn note(profile: &viewer_deid::Profile, choice: Choice) -> String {
    let others = if profile.allow_structured_reports {
        "are emptied"
    } else {
        "are left out"
    };
    if choice.along {
        let texts = if choice.texts {
            "with the names and comments that you typed. Make sure that they name nobody"
        } else {
            "without names, comments and text ROIs"
        };
        return format!(
            "ROIs: The outlines and values of this program go along, {texts}. Reports of other \
             programs {others}."
        );
    }
    let brushes = if profile.clean_descriptors {
        "Brush ROIs go along as segmentations, without their names."
    } else {
        "Brush ROIs go along as segmentations, with the names that you typed. Make sure that \
         they name nobody."
    };
    format!("ROIs: Files with outlines and values {others}. {brushes}")
}

/// What has become of them, and whether that is a loss or needs a look.
pub fn lines(s: &Summary) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut say = |n: usize, one: &str, more: &str, text: &str, warn| {
        if n > 0 {
            out.push((format!("{} {text}", count(n, one, more)), warn));
        }
    };
    say(s.rois, "ROI", "ROIs", "in the copies.", false);
    say(
        s.texts,
        "text of ROIs",
        "texts of ROIs",
        "in the copies. Make sure that nobody is named there.",
        true,
    );
    say(
        s.texts_left_out,
        "name or comment of an ROI",
        "names or comments of ROIs",
        "left out.",
        true,
    );
    let (one, more) = ("text ROI", "text ROIs");
    say(s.text_rois_left_out, one, more, "left out.", true);
    let text = "left out, because the image has no copy.";
    say(s.without_image, "ROI", "ROIs", text, true);
    let text = "left out, because the file cannot be read completely.";
    say(s.unreadable, "ROI", "ROIs", text, true);
    let (one, more) = ("file with ROIs", "files with ROIs");
    say(s.failed.len(), one, more, "left out.", true);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_before_copies_fits_the_choices() {
        let mut profile = viewer_deid::Profile::default();
        let mut choice = Choice::default();
        let text = note(&profile, choice);
        assert!(text.contains("go along, without names") && text.contains("are left out"));
        choice.texts = true;
        assert!(note(&profile, choice).contains("name nobody"));
        choice.along = false;
        let text = note(&profile, choice);
        assert!(text.contains("left out") && text.contains("without their names"));
        profile.allow_structured_reports = true;
        profile.clean_descriptors = false;
        let text = note(&profile, choice);
        assert!(text.contains("emptied") && text.contains("name nobody"));
    }

    #[test]
    fn everything_that_is_missing_is_told() {
        assert!(lines(&Summary::default()).is_empty());
        let summary = Summary {
            rois: 2,
            text_rois_left_out: 1,
            failed: vec![(Default::default(), "why".into())],
            ..Summary::default()
        };
        let text: Vec<_> = lines(&summary).into_iter().map(|l| l.0).collect();
        let expected = [
            "2 ROIs in the copies.",
            "1 text ROI left out.",
            "1 file with ROIs left out.",
        ];
        assert_eq!(text, expected);
    }
}
