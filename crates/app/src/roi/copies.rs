//! ROIs that go along with de-identified copies, for the pages that make them.

use crate::pacs::widgets::{count, hint, warn};
use crate::theme;
use eframe::egui::{
    Align, Checkbox, Frame, Label, RichText, ScrollArea, TextStyle, TextWrapMode, Ui,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use viewer_library::{Library, StoredFile, StudyId};
use viewer_roi_store::{Preview, RoiCopies, StoredObject, Summary};

/// What goes along.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    /// Outlines and values.
    pub along: bool,
    /// Names, comments and text ROIs that the user has seen. No others go along.
    pub texts: HashSet<String>,
}

impl Default for Wanted {
    /// Without what somebody typed, as it can name the patient.
    fn default() -> Self {
        Self {
            along: true,
            texts: HashSet::new(),
        }
    }
}

/// The choice of the user, and what there is to choose from.
pub struct Choice {
    pub along: bool,
    /// Also the texts. They have to be confirmed.
    pub texts: bool,
    /// The user has read the list of texts, and says that they name nobody.
    pub confirmed: bool,
    /// Bring it into sight in the next frame.
    pub show: bool,
    number: u32,
    found: Found,
}

#[derive(Default)]
enum Found {
    #[default]
    Unknown,
    Looking,
    Failed(String),
    There(Preview, Vec<String>),
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            along: true,
            texts: false,
            confirmed: false,
            show: false,
            number: 0,
            found: Found::Unknown,
        }
    }
}

impl Choice {
    /// For other studies, or for one more export. Texts are chosen anew every time.
    pub fn forget(&mut self) {
        self.number += 1;
        self.found = Found::Unknown;
        (self.texts, self.confirmed) = (false, false);
    }

    /// The number of a question to [`look`], when it has to be asked.
    pub fn ask(&mut self) -> Option<u32> {
        let unknown = matches!(self.found, Found::Unknown);
        unknown.then(|| {
            self.found = Found::Looking;
            self.number
        })
    }

    pub fn receive(&mut self, number: u32, found: Result<Preview, String>) {
        if number != self.number {
            return;
        }
        self.confirmed = false;
        self.found = match found {
            Ok(preview) => {
                let lines = preview.texts.iter().flat_map(|t| lines_of(t)).collect();
                Found::There(preview, lines)
            }
            Err(why) => Found::Failed(why),
        };
    }

    pub fn is_known(&self) -> bool {
        matches!(self.found, Found::There(..) | Found::Failed(_))
    }

    pub fn preview(&self) -> Option<&Preview> {
        match &self.found {
            Found::There(preview, _) => Some(preview),
            _ => None,
        }
    }

    fn is_none(&self) -> bool {
        self.preview()
            .is_some_and(|p| p.rois == 0 && p.unreadable == 0)
    }

    /// For the export, or why it cannot begin yet.
    pub fn wanted(&self) -> Result<Wanted, &'static str> {
        let mut out = Wanted {
            along: self.along,
            ..Wanted::default()
        };
        if !self.along || !self.texts {
            return Ok(out);
        }
        let texts = match &self.found {
            Found::There(preview, _) => &preview.texts,
            Found::Failed(_) => {
                return Err("The texts of the ROIs cannot be shown, so leave them out.");
            }
            _ => return Err("Wait until the texts of the ROIs are shown."),
        };
        if !texts.is_empty() && !self.confirmed {
            return Err(
                "Read the texts of the ROIs and confirm that they name nobody, or leave them out.",
            );
        }
        out.texts = texts.iter().cloned().collect();
        Ok(out)
    }
}

/// So that every line can be shown, however long the text is and whatever is in it.
fn lines_of(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        // Marks that turn or hide letters are shown as such.
        let hidden = |c: char| {
            c.is_control() && c != '\t'
                || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
        };
        let letters = line.chars().map(|c| if hidden(c) { '\u{25A1}' } else { c });
        let letters: Vec<char> = letters.collect();
        for part in letters.chunks(200) {
            let first = if out.is_empty() { "\u{2022} " } else { "    " };
            out.push(first.chars().chain(part.iter().copied()).collect());
        }
    }
    out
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

/// What would go along with the files of these studies that are `chosen`. Reads files, so not
/// for the thread that draws.
pub fn look(
    library: &Library,
    studies: &[StudyId],
    chosen: impl Fn(&StoredFile) -> bool,
) -> Result<Preview, String> {
    let mut out = Preview::default();
    for study in studies {
        let files = library.study_files(*study);
        let files = files.map_err(|e| format!("The library cannot be read: {e}."))?;
        let sources = files.iter().filter(|f| chosen(f));
        let sources = sources.filter_map(|f| Some((f.sop_instance_uid.clone()?, f.path.clone())));
        let sources: HashMap<String, PathBuf> = sources.collect();
        out.add(find(&files).preview(&sources));
    }
    Ok(out)
}

pub fn options(ui: &mut Ui, choice: &mut Choice) {
    let drawn = ui.scope(|ui| draw(ui, choice)).response.rect;
    if choice.show && choice.is_known() {
        // The page learns only after a frame how long it has become.
        choice.show = drawn.bottom() > ui.clip_rect().bottom();
        let at_once = eframe::egui::style::ScrollAnimation::none();
        ui.scroll_to_rect_animation(drawn, Some(Align::BOTTOM), at_once);
        ui.ctx().request_repaint();
    }
}

fn draw(ui: &mut Ui, choice: &mut Choice) {
    let (preview, lines) = match &choice.found {
        Found::Unknown | Found::Looking => {
            ui.colored_label(theme::DIM, "Looking for ROIs");
            return;
        }
        Found::Failed(why) => {
            ui.colored_label(theme::ERROR, format!("ROIs cannot be looked for. {why}"));
            return;
        }
        Found::There(..) if choice.is_none() => {
            let text = "ROIs: none of this program or of Horos";
            ui.colored_label(theme::DIM, text);
            return;
        }
        Found::There(preview, lines) => (preview, lines),
    };
    let rois = count(preview.rois, "ROI", "ROIs");
    let name = format!("{rois} of this program or of Horos");
    ui.checkbox(&mut choice.along, name);
    if preview.unreadable > 0 {
        let files = count(preview.unreadable, "file", "files");
        let text = format!("{files} with ROIs cannot be read and will be left out.");
        warn(ui, &text);
    }
    if preview.named > 0 && choice.along {
        let texts = count(preview.named, "text", "texts");
        let text = format!(
            "Left out because of the name, a number or the birth date of the patient: {texts}."
        );
        hint(ui, &text);
    }
    if preview.texts.is_empty() {
        return;
    }
    let texts = count(preview.texts.len(), "text", "texts");
    let name = format!("Names, comments and text ROIs: {texts}");
    let texts_box = ui.add_enabled(choice.along, Checkbox::new(&mut choice.texts, name));
    if texts_box.changed() {
        choice.confirmed = false;
    }
    if !choice.along || !choice.texts {
        return;
    }
    hint(
        ui,
        "Read all of them. The program finds the name of the patient, but not other ways to \
         name somebody.",
    );
    Frame::new()
        .fill(theme::WELL)
        .inner_margin(8)
        .show(ui, |ui| {
            let height = ui.text_style_height(&TextStyle::Body);
            ScrollArea::both()
                .id_salt("roi-texts")
                .max_height(150.0)
                .min_scrolled_height(150.0)
                .auto_shrink([false, true])
                .show_rows(ui, height, lines.len(), |ui, visible| {
                    ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                    for line in &lines[visible] {
                        ui.add(Label::new(RichText::new(line)));
                    }
                });
        });
    ui.checkbox(
        &mut choice.confirmed,
        "I have read these texts, and they name nobody",
    );
}

/// What becomes of ROIs. For the user, before the copies are made.
pub fn note(profile: &viewer_deid::Profile, choice: &Choice) -> String {
    let others = if profile.allow_structured_reports {
        "are emptied"
    } else {
        "are left out"
    };
    if choice.is_none() {
        return format!(
            "ROIs: There are none of this program or of Horos. Other reports {others}."
        );
    }
    if choice.along {
        let texts = if choice.texts {
            "with the names, comments and text ROIs that you have confirmed"
        } else {
            "without names, comments and text ROIs"
        };
        return format!(
            "ROIs: The outlines and values of this program and of Horos go along, {texts}. \
             Reports of other programs {others}."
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
    let text = "left out, because a name can be written in the picture.";
    say(
        s.layers_left_out,
        "layer of ROIs",
        "layers of ROIs",
        text,
        true,
    );
    let text = "left out, because the image has no copy.";
    say(s.without_image, "ROI", "ROIs", text, true);
    let text = "left out, because the file cannot be read completely.";
    say(s.unreadable, "ROI", "ROIs", text, true);
    let text = "of Horos left out, because this program does not have the kind.";
    say(s.other_kind, "ROI", "ROIs", text, true);
    let (one, more) = ("file with ROIs", "files with ROIs");
    say(s.failed.len(), one, more, "left out.", true);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(texts: &[&str]) -> Preview {
        Preview {
            rois: 3,
            texts: texts.iter().map(|t| (*t).to_owned()).collect(),
            ..Preview::default()
        }
    }

    #[test]
    fn the_note_before_copies_fits_the_choices() {
        let mut profile = viewer_deid::Profile::default();
        let mut choice = Choice::default();
        let text = note(&profile, &choice);
        assert!(text.contains("go along, without names") && text.contains("are left out"));
        choice.texts = true;
        assert!(note(&profile, &choice).contains("have confirmed"));
        choice.along = false;
        let text = note(&profile, &choice);
        assert!(text.contains("left out") && text.contains("without their names"));
        profile.allow_structured_reports = true;
        profile.clean_descriptors = false;
        let text = note(&profile, &choice);
        assert!(text.contains("emptied") && text.contains("name nobody"));
        let number = choice.ask().unwrap();
        choice.receive(number, Ok(Preview::default()));
        assert!(note(&profile, &choice).contains("none of this program"));
    }

    #[test]
    fn texts_go_along_only_after_they_were_confirmed() {
        let mut choice = Choice::default();
        assert_eq!(choice.wanted(), Ok(Wanted::default()));
        choice.texts = true;
        assert!(choice.wanted().unwrap_err().contains("Wait"));
        let first = choice.ask().unwrap();
        assert!(choice.ask().is_none() && !choice.is_known());
        choice.receive(first, Ok(preview(&["Lesion", "two\nlines"])));
        assert!(choice.wanted().unwrap_err().contains("confirm"));
        choice.confirmed = true;
        let texts = choice.wanted().unwrap().texts;
        assert_eq!(texts.len(), 2);
        // Other texts need another look, and an answer that comes late is for nobody.
        choice.receive(first, Ok(preview(&["Aunt"])));
        assert!(choice.wanted().is_err());
        choice.forget();
        assert_eq!(choice.wanted(), Ok(Wanted::default()));
        choice.receive(first, Ok(preview(&["Lesion"])));
        assert!(!choice.is_known());
        (choice.texts, choice.confirmed) = (true, true);
        let second = choice.ask().unwrap();
        choice.receive(second, Err("why".into()));
        assert!(choice.wanted().unwrap_err().contains("leave them out"));
        choice.along = false;
        assert!(!choice.wanted().unwrap().along);
    }

    #[test]
    fn nothing_of_a_text_is_hidden() {
        assert_eq!(lines_of("one\r\n\n two"), ["\u{2022} one", "     two"]);
        assert_eq!(lines_of("a\u{202E}b"), ["\u{2022} a\u{25A1}b"]);
        let long = lines_of(&"x".repeat(450));
        assert_eq!(long.len(), 3);
        assert_eq!(long.concat().matches('x').count(), 450);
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
