//! The dialog for sending studies. Nothing is sent before the button that names the node and
//! the number of studies.
//!
//! As in Horos it begins with the node that was used last. Horos keeps the place in its list,
//! already when a node is only looked at, and takes the first one when there are fewer now.
//! Here it is the node of a send that was started, and none when that one has changed.

use super::form::window;
use super::rules::by_hand_text;
use super::widgets::{address, button, count, field, hint, main_button, title, warn};
use super::{Answer, Common, Destination, SETTINGS, show};
use crate::feature::FeatureContext;
use crate::theme;
use eframe::egui::{self, Color32, ComboBox, Frame, Id, Key, Modal, Modifiers, Stroke, Ui};
use std::time::Duration;
use viewer_library::{SeriesId, StudyId};
use viewer_pacs::{Applied, Content, Contents, NodeId, RuleId, Schedule};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Now,
    Later,
    Daily,
}

/// What happens with the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Stay,
    Close,
    /// The studies are to be copied without the patient instead.
    Export,
}

pub struct Send {
    pub studies: Vec<StudyId>,
    /// Only these of them. Empty for whole studies.
    pub series: Vec<(StudyId, SeriesId)>,
    /// Studies, or series, that are still there, and their files.
    pub found: Option<(usize, u64)>,
    /// One of them was merged from studies of different patients.
    pub mixed: bool,
    /// What can be chosen of them. `Some(None)` when it could not be found out.
    pub contents: Option<Option<Contents>>,
    pub what: Content,
    pub node: Option<NodeId>,
    /// The one that was used last, when it was chosen for that.
    last: Option<NodeId>,
    /// The node of the job that is being stored.
    pub destination: Option<Destination>,
    /// As a rule says, and not to the node.
    pub by_rule: bool,
    pub rule: Option<RuleId>,
    pub when: When,
    minutes: String,
    from: String,
    to: String,
    pub busy: bool,
    pub wrong: Option<String>,
    /// Late answers to an earlier dialog are left out.
    number: u32,
}

pub enum Step {
    /// How many studies and files, and whether one has several patients in it.
    Found(usize, u64, bool),
    Contents(Option<Contents>),
    /// The job is stored, with what the user has to know of it, or why not.
    Queued(Result<Option<String>, String>),
}

/// Chooses one of the nodes to send to.
pub fn node_box(ui: &mut Ui, id: &str, node: &mut Option<NodeId>, common: &Common) {
    let name = node.map_or("Choose a node".into(), |n| common.node_name(n));
    let list = ComboBox::from_id_salt(id)
        .selected_text(name)
        .width(200.0)
        .show_ui(ui, |ui| {
            for n in common.nodes.iter().filter(|n| n.config.for_send) {
                // The name is what is chosen, and the rest tells apart those with similar ones.
                ui.horizontal(|ui| {
                    ui.selectable_value(node, Some(n.id), n.config.name.as_str());
                    address(ui, &n.config);
                });
            }
        });
    list.response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Send to"));
}

impl Send {
    pub fn new(
        number: u32,
        mut studies: Vec<StudyId>,
        common: &Common,
        cx: &FeatureContext,
    ) -> Self {
        studies.sort();
        studies.dedup();
        let (library, post) = (cx.services.library.clone(), common.post.clone());
        let asked = studies.clone();
        let this = Self::empty(number, studies, common, cx);
        cx.services.tasks.query(move |_| {
            let rows = asked
                .iter()
                .filter_map(|s| library.study(*s).ok().flatten());
            let (mut n, mut files, mut mixed) = (0, 0, false);
            for row in rows {
                n += 1;
                mixed |= row.merged_patients;
                files += u64::from(row.image_count);
            }
            post.send(Answer::Send(number, Step::Found(n, files, mixed)));
            // Every report is read for this.
            let contents = Contents::of(&library, &asked).ok();
            post.send(Answer::Send(number, Step::Contents(contents)));
        });
        this
    }

    pub fn of_series(
        number: u32,
        mut series: Vec<(StudyId, SeriesId)>,
        common: &Common,
        cx: &FeatureContext,
    ) -> Self {
        series.sort();
        series.dedup();
        let mut studies: Vec<StudyId> = series.iter().map(|s| s.0).collect();
        studies.dedup();
        let (library, post) = (cx.services.library.clone(), common.post.clone());
        let (asked, of) = (series.clone(), studies.clone());
        cx.services.tasks.query(move |_| {
            let row = |study: &StudyId| library.study(*study).ok().flatten();
            let mixed = of.iter().filter_map(row).any(|r| r.merged_patients);
            let rows = of.iter().filter_map(|s| library.series(*s).ok()).flatten();
            let rows = rows.filter(|r| asked.iter().any(|a| a.1 == r.id));
            let files: Vec<u32> = rows.map(|r| r.image_count).collect();
            let sum = files.iter().map(|n| u64::from(*n)).sum();
            post.send(Answer::Send(number, Step::Found(files.len(), sum, mixed)));
            // Which ROIs belong to them is only in the reports.
            let contents = Contents::of_series(&library, &asked).ok();
            post.send(Answer::Send(number, Step::Contents(contents)));
        });
        Self {
            series,
            ..Self::empty(number, studies, common, cx)
        }
    }

    fn empty(number: u32, studies: Vec<StudyId>, common: &Common, cx: &FeatureContext) -> Self {
        let mut nodes = common.nodes.iter().filter(|n| n.config.for_send);
        let last = cx.settings.pacs.last_sent.as_ref();
        let known = last.and_then(|last| nodes.clone().find(|n| Destination::of(n) == *last));
        let known = known.map(|n| n.id);
        // When the last one is gone or another one now, the user says where it goes. A wrong
        // node could be another hospital.
        let only = nodes.next().filter(|_| last.is_none());
        let only = only.filter(|_| nodes.next().is_none()).map(|n| n.id);
        Self {
            studies,
            series: Vec::new(),
            found: None,
            mixed: false,
            contents: None,
            what: Content::default(),
            node: known.or(only),
            last: known,
            destination: None,
            by_rule: false,
            rule: None,
            when: When::Now,
            minutes: "60".into(),
            from: "20:00".into(),
            to: "06:00".into(),
            busy: false,
            wrong: None,
            number,
        }
    }

    /// Offers the rules instead of the nodes.
    pub fn choose_rules(&mut self, common: &Common) {
        self.by_rule = true;
        if let [only] = common.rules.as_slice() {
            self.rule = Some(only.id);
        }
    }

    /// How many files are sent to a node.
    fn files(&self) -> u64 {
        match (&self.contents, self.found) {
            (Some(Some(contents)), _) => contents.images(self.what).len() as u64,
            // Of series it is not known yet which ROIs go along.
            (_, Some((_, files))) if self.what == Content::default() && !self.is_part() => files,
            _ => 0,
        }
    }

    /// Some series, and not whole studies.
    fn is_part(&self) -> bool {
        !self.series.is_empty()
    }

    /// What is not certain about the ROIs, because files cannot be read.
    pub fn unread(&self) -> Option<String> {
        let Some(contents) = &self.contents else {
            return None;
        };
        let Some(contents) = contents else {
            let all = self.what == Content::default() && !self.is_part();
            let text = "The studies could not be looked through for key images and ROIs.";
            return (!all).then(|| text.into());
        };
        let files = match contents.unread(self.what) {
            0 => return None,
            n => count(n, "file", "files"),
        };
        Some(match self.what.key_images {
            true => format!(
                "Not readable: {files} that may have ROIs on the key images. Such ROIs are not \
                 sent, or only older ones."
            ),
            false => format!(
                "Not readable: {files} that may have ROIs. What cannot be read is sent as well."
            ),
        })
    }

    pub fn number(&self) -> u32 {
        self.number
    }

    pub fn schedule(&self) -> Result<Schedule, String> {
        match self.when {
            When::Now => Ok(Schedule::Now),
            When::Later => match self.minutes.trim().parse::<u64>() {
                Ok(m @ 1..=10_080) => Ok(Schedule::After(Duration::from_secs(m * 60))),
                _ => Err("Write a number of minutes, up to 10080 for a week.".into()),
            },
            When::Daily => window(&self.from, &self.to).map(Schedule::Daily),
        }
    }

    /// Stores the job. The service sends it.
    pub fn send(&mut self, common: &Common) {
        if self.busy {
            return;
        }
        if self.by_rule {
            return self.apply(common);
        }
        let Some(node) = self.node else {
            return;
        };
        let when = match self.schedule() {
            Ok(when) => when,
            Err(e) => {
                self.wrong = Some(e);
                return;
            }
        };
        (self.wrong, self.busy) = (None, true);
        let to = common.nodes.iter().find(|n| n.id == node);
        self.destination = to.map(Destination::of);
        let (studies, what, number) = (self.studies.clone(), self.what, self.number);
        let series = self.series.clone();
        common.link.ask(move |service, post| {
            let job = match series.is_empty() {
                true => service.send_studies(&studies, what, node, when),
                false => service.send_series(&series, what, node, when),
            };
            let job = job.map(|_| None).map_err(|e| e.to_string());
            post.send(Answer::Send(number, Step::Queued(job)));
        });
    }

    fn apply(&mut self, common: &Common) {
        let Some(rule) = self.rule else {
            return;
        };
        (self.wrong, self.busy) = (None, true);
        let (studies, number) = (self.studies.clone(), self.number);
        common.link.ask(move |service, post| {
            let applied = service.apply_rule(rule, &studies);
            let applied = applied.map_err(|e| e.to_string());
            let step = Step::Queued(applied.and_then(|a| match (a.files, applied_text(&a)) {
                (0, Some(why)) => Err(why),
                (0, None) => Err("there is no file that the rule sends".into()),
                (_, note) => Ok(note.map(|n| format!("The rest is sent, but {n}."))),
            }));
            post.send(Answer::Send(number, step));
        });
    }

    pub fn ui(&mut self, ctx: &egui::Context, common: &Common, cx: &mut FeatureContext) -> Next {
        let screen = ctx.content_rect().size();
        let modal = Modal::new(Id::unique("send-dialog"))
            .backdrop_color(Color32::from_black_alpha(130))
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .stroke(Stroke::new(1.0, theme::LINE))
                    .corner_radius(theme::RADIUS)
                    .inner_margin(16),
            )
            .show(ctx, |ui| {
                ui.set_width(480.0_f32.min(screen.x - 56.0));
                self.content(ui, common, cx)
            });
        // A click beside the dialog does nothing.
        let escape = modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        match modal.inner {
            Next::Stay if escape && !self.busy => Next::Close,
            next => next,
        }
    }

    fn content(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) -> Next {
        ui.spacing_mut().item_spacing.y = 8.0;
        let part = self.is_part();
        let studies = match part {
            false => {
                let n = self.found.map_or(self.studies.len(), |f| f.0);
                count(n, "study", "studies")
            }
            true => {
                let n = self.found.map_or(self.series.len(), |f| f.0);
                count(n, "series", "series")
            }
        };
        title(ui, &format!("Send {studies}"));
        if self.found.is_some() && !self.by_rule {
            let files = count(self.files() as usize, "file", "files");
            ui.colored_label(theme::DIM, files);
        }
        if part {
            hint(
                ui,
                "Only these series are sent, and not the rest of the study.",
            );
        }
        if self.mixed && part {
            let text = "Different patients are merged here. Each series is sent with its own \
                        patient and date.";
            warn(ui, text);
        } else if self.mixed {
            let text = "Different patients are merged here, and the original studies are sent, each \
                        with its own patient and date.";
            warn(ui, text);
        }
        let (mut close, mut export) = (false, false);
        if !part && (self.by_rule || !common.rules.is_empty()) {
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.by_rule, false, "To a node");
                ui.radio_value(&mut self.by_rule, true, "By a routing rule");
            });
        }
        if self.by_rule {
            close |= self.rules(ui, common, cx);
        } else {
            close |= self.nodes(ui, common, cx);
        }
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            close |= button(ui, "Cancel", !self.busy).clicked();
            let to = match (self.by_rule, self.node, self.rule) {
                (false, Some(node), _) => format!(" to {}", common.node_name(node)),
                (true, _, Some(rule)) => match common.rules.iter().find(|r| r.id == rule) {
                    Some(rule) => format!(" by “{}”", rule.config.name),
                    None => String::new(),
                },
                _ => String::new(),
            };
            let what = match self.what.key_images && !self.by_rule {
                true => "key images of ",
                false => "",
            };
            let text = format!("Send {what}{studies}{to}");
            let some = match self.by_rule {
                true => self.found.is_some_and(|f| f.1 > 0),
                false => self.files() > 0,
            };
            let ready = !to.is_empty() && !self.busy && some;
            let send = main_button(ui, &text, ready);
            if send.clicked() && !is_left_over(&send) {
                self.send(common);
            }
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            hint(ui, "To give images away without the patient:");
            let copies = match part {
                true => "De-identified copies of the whole study…",
                false => "De-identified copies…",
            };
            if button(ui, copies, !self.busy).clicked() {
                export = true;
            }
        });
        match (export, close) {
            (true, _) => Next::Export,
            (_, true) => Next::Close,
            _ => Next::Stay,
        }
    }

    /// Which node, and what of the studies. True when the dialog is to be left.
    fn nodes(&mut self, ui: &mut Ui, common: &Common, cx: &FeatureContext) -> bool {
        let mut close = false;
        if common.nodes.iter().any(|n| n.config.for_send) {
            ui.horizontal(|ui| {
                ui.label("To");
                node_box(ui, "send-node", &mut self.node, common);
            });
        } else {
            ui.label("There is no node to send to yet.");
            if button(ui, "Add a node", true).clicked() {
                show(cx, SETTINGS);
                close = true;
            }
        }
        if let Some(node) = self.node {
            if let Some(node) = common.nodes.iter().find(|n| n.id == node) {
                let c = &node.config;
                hint(
                    ui,
                    &format!("{} at {}, port {}", c.ae_title, c.host, c.port),
                );
            }
            if self.last == Some(node) {
                hint(ui, "This node was used last.");
            }
            warn_plain(ui, common, node);
        }
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.what.key_images, false, "All images");
            ui.radio_value(&mut self.what.key_images, true, "Only key images");
        });
        ui.checkbox(&mut self.what.rois, "With the ROIs");
        let what = self.what;
        let nothing = matches!(&self.contents, Some(Some(c)) if c.images(what).is_empty());
        match (what.key_images, what.rois) {
            (true, _) if nothing && self.is_part() => {
                warn(ui, "These series have no key images.");
            }
            (true, _) if nothing => warn(ui, "These studies have no key images."),
            (true, true) => hint(
                ui,
                "The ROIs on the key images go along, with the names and comments that you typed.",
            ),
            (true, false) => {}
            (false, true) => hint(ui, crate::roi::NOTE_ON_SENDING),
            (false, false) => hint(
                ui,
                "ROIs that were drawn here or in Horos stay here. Reports and segmentations of other programs go along.",
            ),
        }
        if let Some(text) = self.unread().filter(|_| !nothing) {
            warn(ui, &text);
        }
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.when, When::Now, "Now");
            ui.radio_value(&mut self.when, When::Later, "Later");
            ui.radio_value(&mut self.when, When::Daily, "At a time of day");
        });
        ui.horizontal(|ui| match self.when {
            When::Now => {}
            When::Later => drop(field(ui, "In minutes", &mut self.minutes, 70.0, "60")),
            When::Daily => {
                field(ui, "Begin", &mut self.from, 60.0, "20:00");
                field(ui, "End", &mut self.to, 60.0, "06:00");
            }
        });
        close
    }

    /// Which rule. True when the dialog is to be left.
    fn rules(&mut self, ui: &mut Ui, common: &Common, cx: &FeatureContext) -> bool {
        if common.rules.is_empty() {
            ui.label("There is no routing rule yet.");
            if button(ui, "Add a rule", true).clicked() {
                show(cx, SETTINGS);
                return true;
            }
            return false;
        }
        let find = |id: RuleId| common.rules.iter().find(|r| r.id == id);
        let chosen = self.rule.and_then(find);
        let name = chosen.map_or("Choose a rule", |r| r.config.name.as_str());
        ui.horizontal(|ui| {
            ui.label("Rule");
            let list = ComboBox::from_id_salt("send-rule")
                .selected_text(name)
                .width(200.0)
                .show_ui(ui, |ui| {
                    for r in &common.rules {
                        ui.selectable_value(&mut self.rule, Some(r.id), r.config.name.as_str());
                    }
                });
            list.response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Rule"));
        });
        if let Some(rule) = self.rule.and_then(find) {
            let node = rule.config.node;
            ui.label(by_hand_text(&rule.config, &common.node_name(node)));
            warn_plain(ui, common, node);
            hint(
                ui,
                "What the rule has sent before is sent again. What came from its node is not sent back.",
            );
        }
        false
    }
}

/// The click belongs to what opened the dialog: the second one of a double click, or a key that
/// is still held.
fn is_left_over(button: &egui::Response) -> bool {
    let held = |e: &egui::Event| matches!(e, egui::Event::Key { repeat: true, .. });
    button.double_clicked() || button.ctx.input(|i| i.events.iter().any(held))
}

fn warn_plain(ui: &mut Ui, common: &Common, node: NodeId) {
    if common.is_plain(node) {
        let text = "This connection is not encrypted. Names and images can be read on the way.";
        warn(ui, text);
    }
}

/// What a rule has not sent, and why.
fn applied_text(applied: &Applied) -> Option<String> {
    let mut all = Vec::new();
    if applied.others > 0 {
        let studies = count(applied.others as usize, "study does", "studies do");
        all.push(format!("{studies} not match the conditions of the rule"));
    }
    if applied.from_there > 0 {
        let files = count(applied.from_there as usize, "file", "files");
        all.push(format!("{files} came from this node"));
    }
    (!all.is_empty()).then(|| all.join(", and "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_says_what_it_has_not_sent() {
        let mut applied = Applied::default();
        assert_eq!(applied_text(&applied), None);
        applied.others = 1;
        let text = "1 study does not match the conditions of the rule";
        assert_eq!(applied_text(&applied).unwrap(), text);
        applied.from_there = 2;
        let text = format!("{text}, and 2 files came from this node");
        assert_eq!(applied_text(&applied), Some(text));
    }
}
