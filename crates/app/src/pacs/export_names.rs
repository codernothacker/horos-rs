//! What de-identified copies call the patients, and choices that are kept for the next time.

use super::Settings;
use super::widgets::{button, field, hint, warn};
use crate::theme;
use eframe::egui::{self, Grid, RichText, ScrollArea, Ui};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use viewer_deid::{Dates, NewPatient, Profile};
use viewer_library::{Library, PatientId, StudyId, display_name};

/// A patient of the chosen studies, and what the copies are to say instead.
#[derive(Clone, Debug)]
pub struct Renamed {
    patient: PatientId,
    pub studies: Vec<StudyId>,
    /// As in the library, for the user alone.
    pub before: String,
    /// Name and ID, folded, to see whether a new one is the old one of somebody here.
    known: [String; 2],
    pub name: String,
    pub id: String,
}

#[derive(Default)]
pub struct Names {
    /// The user wants to choose.
    pub own: bool,
    pub patients: Vec<Renamed>,
    /// Before the numbers, for all of them at once.
    pub word: String,
    asked: bool,
    failed: Option<String>,
    number: u32,
}

fn folded(text: &str) -> String {
    let words = text.split(|c: char| c.is_whitespace() || matches!(c, '^' | ','));
    let words: Vec<String> = words
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    words.join(" ")
}

pub type Found = Result<Vec<Renamed>, String>;

/// Not on the UI thread.
pub fn patients(library: &Library, studies: &[StudyId]) -> Found {
    let mut out: Vec<Renamed> = Vec::new();
    for study in studies {
        let row = library.study(*study).map_err(|e| e.to_string())?;
        let Some(row) = row else {
            continue;
        };
        if let Some(known) = out.iter_mut().find(|p| p.patient == row.patient) {
            known.studies.push(*study);
            continue;
        }
        let name = display_name(&row.patient_name);
        out.push(Renamed {
            patient: row.patient,
            studies: vec![*study],
            before: match row.patient_id.trim() {
                "" => name.clone(),
                id => format!("{name} ({id})"),
            },
            known: [folded(&name), folded(&row.patient_id)],
            name: String::new(),
            id: String::new(),
        });
    }
    out.sort_by(|a, b| (&a.before, a.patient.0).cmp(&(&b.before, b.patient.0)));
    Ok(out)
}

impl Names {
    /// For other studies, or another export.
    pub fn forget(&mut self) {
        let number = self.number + 1;
        *self = Self {
            number,
            word: std::mem::take(&mut self.word),
            ..Self::default()
        };
    }

    /// The number of the question, when it has to be asked.
    pub fn ask(&mut self) -> Option<u32> {
        if !self.own || self.asked {
            return None;
        }
        self.asked = true;
        Some(self.number)
    }

    pub fn receive(&mut self, number: u32, found: Found) {
        if number == self.number {
            match found {
                Ok(patients) => self.patients = patients,
                Err(e) => self.failed = Some(e),
            }
        }
    }

    pub fn is_known(&self) -> bool {
        !self.own || !self.patients.is_empty() || self.failed.is_some()
    }

    /// "Case 1", "Case 2" and so on, in the order of the list.
    pub fn number_them(&mut self) {
        let word = match self.word.trim() {
            "" => "Case",
            word => word,
        };
        for (n, patient) in self.patients.iter_mut().enumerate() {
            patient.id = format!("{word} {}", n + 1);
            patient.name = patient.id.clone();
        }
    }

    /// What was typed, or why it cannot be used. Those without anything get a code.
    pub fn wanted(&self) -> Result<HashMap<StudyId, NewPatient>, String> {
        let mut out = HashMap::new();
        if !self.own {
            return Ok(out);
        }
        if !self.is_known() || self.failed.is_some() {
            return Err("The patients are not read yet. Try again in a moment.".into());
        }
        let known: HashSet<&str> = self
            .patients
            .iter()
            .flat_map(|p| p.known.iter().map(String::as_str))
            .filter(|k| !k.is_empty())
            .collect();
        let mut ids = HashSet::new();
        for (n, patient) in self.patients.iter().enumerate() {
            let line = n + 1;
            if patient.id.trim().is_empty() && patient.name.trim().is_empty() {
                continue;
            }
            // A name alone would make one patient of all without an ID.
            let new = NewPatient::new(&patient.name, &patient.id).map_err(|e| match e {
                viewer_deid::Error::Replacement { reason, .. } => format!("Line {line}: {reason}."),
                e => format!("Line {line}: {e}."),
            })?;
            for text in [new.name(), new.id()] {
                if known.contains(folded(text).as_str()) {
                    return Err(format!(
                        "Line {line}: this is the name or ID of a patient. Type another one."
                    ));
                }
            }
            if !ids.insert(new.id().to_lowercase()) {
                return Err(format!(
                    "Line {line}: another patient has the same new ID. The copies would be of one \
                     patient."
                ));
            }
            out.extend(patient.studies.iter().map(|s| (*s, new.clone())));
        }
        Ok(out)
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        ui.checkbox(
            &mut self.own,
            "Give the patients names and IDs of your choice",
        );
        if !self.own {
            return;
        }
        if let Some(e) = &self.failed {
            ui.colored_label(theme::ERROR, format!("The patients cannot be read: {e}"));
            return;
        }
        if self.patients.is_empty() {
            hint(ui, "Reading the patients");
            return;
        }
        ui.horizontal(|ui| {
            field(ui, "Word before the numbers", &mut self.word, 140.0, "Case");
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                if button(ui, "Number them", true).clicked() {
                    self.number_them();
                }
            });
        });
        ScrollArea::vertical()
            .id_salt("new-names")
            .max_height(200.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                Grid::new("new-names").num_columns(3).show(ui, |ui| {
                    for title in ["Patient", "New name", "New ID"] {
                        ui.label(RichText::new(title).size(theme::SMALL).color(theme::DIM));
                    }
                    ui.end_row();
                    for (n, patient) in self.patients.iter_mut().enumerate() {
                        ui.add_sized([240.0, 20.0], egui::Label::new(&patient.before).truncate());
                        for (value, what) in
                            [(&mut patient.name, "New name"), (&mut patient.id, "New ID")]
                        {
                            let field = egui::TextEdit::singleline(value);
                            let field = ui.add(field.desired_width(170.0).hint_text("a code"));
                            let label = format!("{what} of patient {}", n + 1);
                            ui.ctx().accesskit_node_builder(field.id, |node| {
                                node.set_label(label);
                            });
                        }
                        ui.end_row();
                    }
                });
            });
        hint(
            ui,
            "Whoever has nothing here gets a made-up code. A name or ID that repeats one of the \
             patient is refused.",
        );
    }
}

/// Choices with a name, without anything about a patient.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub name: String,
    /// "remove", "shift" or "keep". Whatever else it says, they are removed.
    dates: String,
    characteristics: bool,
    device: bool,
    uids: bool,
    overlays: bool,
    structured_reports: bool,
    documents: bool,
    videos: bool,
}

impl Saved {
    pub fn of(name: &str, p: &Profile) -> Self {
        let dates = match p.dates {
            Dates::Remove => "remove",
            Dates::Shift => "shift",
            Dates::Keep => "keep",
        };
        Self {
            name: name.trim().to_owned(),
            dates: dates.into(),
            characteristics: p.retain_patient_characteristics,
            device: p.retain_device_identity,
            uids: p.retain_uids,
            overlays: p.keep_overlays,
            structured_reports: p.allow_structured_reports,
            documents: p.allow_encapsulated_documents,
            videos: p.allow_videos,
        }
    }

    pub fn profile(&self) -> Profile {
        let mut p = Profile::default();
        p.dates = match self.dates.as_str() {
            "shift" => Dates::Shift,
            "keep" => Dates::Keep,
            _ => Dates::Remove,
        };
        p.retain_patient_characteristics = self.characteristics;
        p.retain_device_identity = self.device;
        p.retain_uids = self.uids;
        p.keep_overlays = self.overlays;
        p.allow_structured_reports = self.structured_reports;
        p.allow_encapsulated_documents = self.documents;
        p.allow_videos = self.videos;
        p
    }
}

/// The menu with them. Returns whether the settings have changed.
pub fn saved_ui(
    ui: &mut Ui,
    profile: &mut Profile,
    name: &mut String,
    settings: &mut Settings,
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.menu_button("Saved choices", |ui| {
            if ui.button("The basic profile").clicked() {
                *profile = Profile::default();
            }
            let mut gone = None;
            for (n, saved) in settings.copies.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.button(&saved.name).clicked() {
                        *profile = saved.profile();
                        name.clone_from(&saved.name);
                        ui.close();
                    }
                    let label = format!("Delete {}", saved.name);
                    if ui.small_button(label).clicked() {
                        gone = Some(n);
                    }
                });
            }
            if let Some(n) = gone {
                settings.copies.remove(n);
                changed = true;
            }
        });
        let field = egui::TextEdit::singleline(name);
        let field = ui.add(field.desired_width(150.0).hint_text("a name for them"));
        ui.ctx().accesskit_node_builder(field.id, |node| {
            node.set_label("Name of the choices");
        });
        let named = !name.trim().is_empty();
        if button(ui, "Save these choices", named).clicked() {
            let saved = Saved::of(name, profile);
            settings.copies.retain(|s| s.name != saved.name);
            settings.copies.push(saved);
            settings.copies.sort_by(|a, b| a.name.cmp(&b.name));
            changed = true;
        }
    });
    if profile.retain_uids {
        warn(ui, "With these choices the UIDs lead to the originals.");
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patient(n: i64, name: &str, id: &str) -> Renamed {
        Renamed {
            patient: PatientId(n),
            studies: vec![StudyId(n), StudyId(n + 100)],
            before: name.into(),
            known: [folded(&display_name(name)), folded(id)],
            name: String::new(),
            id: String::new(),
        }
    }

    #[test]
    fn new_names_are_neither_old_ones_nor_the_same_for_two() {
        let mut names = Names {
            own: true,
            patients: vec![patient(1, "Doe^Jane", "A-1"), patient(2, "Roe^Rick", "B-2")],
            ..Names::default()
        };
        // Nothing typed is a code for both.
        assert!(names.wanted().unwrap().is_empty());
        names.number_them();
        let wanted = names.wanted().unwrap();
        assert_eq!(wanted.len(), 4);
        assert_eq!(wanted[&StudyId(102)].id(), "Case 2");
        for (id, why) in [
            ("case 1", "same new ID"),
            // Of the other patient.
            ("a-1", "of a patient"),
            ("doe, jane", "of a patient"),
            ("", "ID"),
            ("B\\C", "ID"),
        ] {
            names.patients[1].id = id.into();
            let refused = names.wanted().unwrap_err();
            assert!(refused.contains(why), "{id}: {refused}");
        }
        names.own = false;
        assert!(names.wanted().unwrap().is_empty());
    }

    #[test]
    fn choices_come_back_as_they_were() {
        let mut p = Profile::default();
        p.dates = Dates::Shift;
        p.retain_device_identity = true;
        p.allow_videos = true;
        let text = serde_json::to_string(&Saved::of(" Trial ", &p)).unwrap();
        let saved: Saved = serde_json::from_str(&text).unwrap();
        assert_eq!(saved.name, "Trial");
        let back = saved.profile();
        assert_eq!(Saved::of("Trial", &back), saved);
        assert!(back.dates == Dates::Shift && back.retain_device_identity && back.allow_videos);
        assert!(!back.retain_uids && back.clean_descriptors);
        // What a file does not say, or says wrong, removes.
        let damaged: Saved = serde_json::from_str(r#"{"name":"x","dates":"?"}"#).unwrap();
        p = damaged.profile();
        assert!(p.dates == Dates::Remove && !p.retain_uids && !p.keep_overlays);
    }
}
