//! The tab with the workspaces.

use super::page::{card, small, whole};
use super::workspaces::{self, Draft, Workspace};
use super::{Answer, Read};
use crate::browser::date;
use crate::feature::{FeatureContext, Request};
use crate::pacs::widgets::{
    Answered, button, count, field, hint, main_button, question, time, title, warn,
};
use crate::tasks::Post;
use eframe::egui::{Key, RichText, Ui};
use viewer_library::display_name;

type Change = Box<dyn FnOnce(&mut Vec<Workspace>) + Send>;

#[derive(Default)]
pub struct Page {
    kept: Option<Read>,
    /// Read, saved or opened.
    waits: bool,
    /// What can be saved, and what it is about.
    draft: Option<(Draft, String)>,
    name: String,
    /// The one that gets another name, and what is typed.
    renames: Option<(u64, String)>,
    removes: Option<u64>,
    /// The last thing that happened, and whether it went well.
    said: Option<(String, bool)>,
}

impl Page {
    pub fn begin(&mut self, draft: Draft, about: String) {
        self.draft = Some((draft, about));
        self.name = String::new();
        self.said = None;
    }

    /// The tab is closed.
    pub fn leave(&mut self) {
        *self = Self::default();
    }

    pub fn settled(&self) -> bool {
        !self.waits
    }

    pub fn names(&self) -> Vec<&str> {
        let all = self.kept.as_ref().and_then(|k| k.as_ref().ok());
        let all = all.into_iter().flat_map(|k| &k.0.all);
        all.map(|w| w.name.as_str()).collect()
    }

    /// What the user reads about the last thing that happened.
    #[cfg(test)]
    pub fn said(&self) -> Option<&(String, bool)> {
        self.said.as_ref()
    }

    /// Reads the file, after `work` has changed it.
    fn ask(&mut self, cx: &FeatureContext, post: &Post<Answer>, work: Option<Change>) {
        self.waits = true;
        let (library, post) = (cx.services.library.clone(), post.clone());
        cx.services.tasks.query(move |_| {
            let folder = library.root();
            let kept = match work {
                Some(work) => workspaces::change(folder, work),
                None => workspaces::read(folder),
            };
            post.send(Answer::Kept(kept.map(|kept| {
                let patients = kept.all.iter().map(|w| w.patient(&library)).collect();
                (kept, patients)
            })));
        });
    }

    pub fn is_read(&self) -> bool {
        self.kept.is_some() && !self.waits
    }

    pub fn save_as(&mut self, name: String, cx: &FeatureContext, post: &Post<Answer>) {
        self.name = name;
        self.save(cx, post);
    }

    /// Under the name that is typed. One with this name is replaced.
    pub fn save(&mut self, cx: &FeatureContext, post: &Post<Answer>) {
        let Some((draft, _)) = self.draft.take() else {
            return;
        };
        self.waits = true;
        let name = match self.name.trim() {
            "" => self.next_name(),
            name => name.to_owned(),
        };
        let (library, post) = (cx.services.library.clone(), post.clone());
        cx.services.tasks.query(move |_| {
            let save = || {
                let (mut new, left_out) = Workspace::new(&library, &draft, &name)?;
                workspaces::change(library.root(), |all| {
                    if let Some(old) = all.iter_mut().find(|w| w.name == new.name) {
                        new.id = old.id;
                        *old = new;
                    } else {
                        all.push(new);
                    }
                })?;
                Ok(left_out)
            };
            post.send(Answer::Saved(save()));
        });
    }

    fn next_name(&self) -> String {
        let names = self.names();
        let free = (1..).map(|n| format!("Workspace {n}"));
        let mut free = free.filter(|n| !names.contains(&n.as_str()));
        free.next().unwrap_or_default()
    }

    pub fn open(&mut self, name: &str, cx: &FeatureContext, post: &Post<Answer>) {
        let kept = self.kept.as_ref().and_then(|k| k.as_ref().ok());
        let found = kept.and_then(|k| k.0.all.iter().find(|w| w.name == name));
        let Some(workspace) = found.cloned() else {
            return;
        };
        self.waits = true;
        let (library, post) = (cx.services.library.clone(), post.clone());
        cx.services.tasks.query(move |_| {
            let opened = workspace.open(&library).map(Box::new);
            post.send(Answer::Opened(workspace.name, opened));
        });
    }

    pub fn receive(&mut self, answer: Answer, cx: &FeatureContext, post: &Post<Answer>) {
        self.waits = false;
        match answer {
            Answer::Kept(kept) => self.kept = Some(kept),
            Answer::Saved(Ok(left_out)) => {
                let mut text = "The workspace is saved.".to_owned();
                if left_out > 0 {
                    let what = count(left_out, "open study or window", "open studies or windows");
                    text += &format!(
                        " {what} of other patients were left out: a workspace is about one \
                         patient."
                    );
                }
                self.said = Some((text, left_out == 0));
                self.ask(cx, post, None);
            }
            Answer::Saved(Err(e)) => self.said = Some((format!("Not saved: {e}."), false)),
            Answer::Opened(_, Ok(opened)) => {
                self.said = None;
                cx.services.ask(Request::OpenWorkspace(opened));
            }
            Answer::Opened(name, Err(e)) => self.said = Some((format!("{name}: {e}"), false)),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext, post: &Post<Answer>) {
        if self.kept.is_none() && !self.waits {
            self.ask(cx, post, None);
        }
        whole(ui, |ui| {
            if self.draft.is_some() {
                card(ui, |ui| self.saving(ui, cx, post));
            }
            card(ui, |ui| {
                title(ui, "Workspaces");
                hint(
                    ui,
                    "A workspace brings the studies of one patient back as they were: windows, \
                     series, images, zoom and window level, and MPR, curved MPR and 3D.",
                );
                if let Some((text, good)) = &self.said {
                    if *good {
                        ui.label(text);
                    } else {
                        warn(ui, text);
                    }
                }
                self.list(ui, cx, post);
            });
        });
    }

    fn saving(&mut self, ui: &mut Ui, cx: &FeatureContext, post: &Post<Answer>) {
        let Some((_, about)) = &self.draft else {
            return;
        };
        title(ui, "Save Workspace State");
        if cx.settings.viewer.hide_identity {
            hint(
                ui,
                "What is open now for the patient of the study that was in front.",
            );
        } else {
            ui.label(format!("What is open now for: {about}"));
        }
        let example = self.next_name();
        let exists = self.names().contains(&self.name.trim());
        let (mut save, mut cancel) = (false, false);
        ui.horizontal_wrapped(|ui| {
            let name = field(ui, "Name of the workspace", &mut self.name, 280.0, &example);
            save = name.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.vertical(|ui| {
                ui.add_space(17.0);
                ui.horizontal(|ui| {
                    let words = if exists {
                        "Replace It"
                    } else {
                        "Save Workspace"
                    };
                    save |= main_button(ui, words, !self.waits).clicked();
                    cancel = button(ui, "Cancel", true).clicked();
                });
            });
        });
        if exists {
            warn(ui, "There is one with this name, which would be gone.");
        }
        if save && !self.waits {
            self.save(cx, post);
        } else if cancel {
            self.draft = None;
        }
    }

    fn list(&mut self, ui: &mut Ui, cx: &FeatureContext, post: &Post<Answer>) {
        let (kept, patients) = match self.kept.take() {
            None => {
                hint(ui, "The workspaces are being read.");
                return;
            }
            Some(Err(e)) => {
                warn(ui, &format!("{e}."));
                self.kept = Some(Err(e));
                return;
            }
            Some(Ok(kept)) => kept,
        };
        if kept.damaged {
            let text = "The file with the workspaces is damaged. It is kept beside the new one \
                        when a workspace is saved.";
            warn(ui, text);
        }
        if !kept.strange.is_empty() {
            let n = count(kept.strange.len(), "workspace", "workspaces");
            warn(ui, &format!("{n} cannot be read, and stay in the file."));
        }
        if kept.all.is_empty() {
            hint(
                ui,
                "None is saved. Open studies, and then choose Window, Save Workspace State.",
            );
        }
        let hide = cx.settings.viewer.hide_identity;
        let mut open = None;
        let mut change: Option<Change> = None;
        // The last one is the first.
        for (workspace, patient) in kept.all.iter().zip(&patients).rev() {
            let id = workspace.id;
            ui.separator();
            ui.push_id(id, |ui| {
                if let Some((_, typed)) = self.renames.as_mut().filter(|r| r.0 == id) {
                    let (mut done, mut stop) = (false, false);
                    ui.horizontal_wrapped(|ui| {
                        let name = field(ui, "Another name", typed, 280.0, "");
                        done = name.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        done |= button(ui, "Rename", !typed.trim().is_empty()).clicked();
                        stop = button(ui, "Cancel", true).clicked();
                    });
                    let typed = typed.trim().to_owned();
                    let taken = kept.all.iter().any(|w| w.id != id && w.name == typed);
                    if taken {
                        warn(ui, "Another one has this name.");
                    }
                    if done && !typed.is_empty() && !taken {
                        change = Some(Box::new(move |all| {
                            for w in all.iter_mut().filter(|w| w.id == id) {
                                w.name.clone_from(&typed);
                            }
                        }));
                        stop = true;
                    }
                    if stop {
                        self.renames = None;
                    }
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&workspace.name).strong());
                    let [studies, windows] = workspace.counts();
                    let mut about = vec![count(studies, "study", "studies")];
                    if windows > 0 {
                        about.push(count(
                            windows,
                            "window with planes or 3D",
                            "windows with planes or 3D",
                        ));
                    }
                    about.push(format!("saved {}", time(workspace.saved)));
                    hint(ui, &about.join(", "));
                });
                ui.horizontal_wrapped(|ui| {
                    match patient {
                        Some(_) if hide => hint(ui, "The name is hidden"),
                        Some(row) => {
                            let birth = date(&row.patient_birth_date);
                            let who = [&display_name(&row.patient_name), &row.patient_id, &birth];
                            let who = who.map(|t| t.trim().to_owned());
                            let who: Vec<String> =
                                who.into_iter().filter(|t| !t.is_empty()).collect();
                            ui.label(match who.is_empty() {
                                true => "A patient without a name".to_owned(),
                                false => who.join(", "),
                            });
                        }
                        None => hint(ui, "Its studies are not in the library any more"),
                    }
                    let ready = patient.is_some() && !self.waits;
                    let name = format!("Open workspace {}", workspace.name);
                    if small(ui, "Open", &name, ready) {
                        open = Some(workspace.name.clone());
                    }
                    if small(
                        ui,
                        "Rename\u{2026}",
                        &format!("Rename {}", workspace.name),
                        true,
                    ) {
                        self.renames = Some((id, workspace.name.clone()));
                    }
                    if small(
                        ui,
                        "Delete\u{2026}",
                        &format!("Delete {}", workspace.name),
                        true,
                    ) {
                        self.removes = Some(id);
                    }
                });
                if self.removes == Some(id) {
                    let text = "Delete this workspace? The studies stay in the library.";
                    match question(ui, text, "Delete Workspace") {
                        Answered::NotYet => {}
                        Answered::No => self.removes = None,
                        Answered::Yes => {
                            self.removes = None;
                            change = Some(Box::new(move |all| all.retain(|w| w.id != id)));
                        }
                    }
                }
            });
        }
        self.kept = Some(Ok((kept, patients)));
        if let Some(name) = open {
            self.open(&name, cx, post);
        }
        if change.is_some() {
            self.ask(cx, post, change);
        }
    }
}
