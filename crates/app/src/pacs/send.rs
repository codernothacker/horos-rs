//! The dialog for sending studies. Nothing is sent before the button that names the node and
//! the number of studies.

use super::form::window;
use super::widgets::{button, count, field, hint, main_button, title};
use super::{Answer, Common, SETTINGS, show};
use crate::feature::FeatureContext;
use crate::theme;
use eframe::egui::{
    self, Color32, ComboBox, Frame, Id, Key, Modal, Modifiers, RichText, Stroke, Ui,
};
use std::time::Duration;
use viewer_library::StudyId;
use viewer_pacs::{NodeId, Schedule};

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
    /// Studies that are still there, and their files.
    pub found: Option<(usize, u64)>,
    /// One of them was merged from studies of different patients.
    pub mixed: bool,
    pub node: Option<NodeId>,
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
    /// The job is stored, or why not.
    Queued(Result<(), String>),
}

/// Chooses one of the nodes to send to.
pub fn node_box(ui: &mut Ui, id: &str, node: &mut Option<NodeId>, common: &Common) {
    let name = node.map_or("Choose a node".into(), |n| common.node_name(n));
    let list = ComboBox::from_id_salt(id)
        .selected_text(name)
        .width(200.0)
        .show_ui(ui, |ui| {
            for n in common.nodes.iter().filter(|n| n.config.for_send) {
                ui.selectable_value(node, Some(n.id), n.config.name.as_str());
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
        });
        // With several nodes the user says which one: a wrong one could be another hospital.
        let mut nodes = common.nodes.iter().filter(|n| n.config.for_send);
        let only = nodes
            .next()
            .map(|n| n.id)
            .filter(|_| nodes.next().is_none());
        Self {
            studies,
            found: None,
            mixed: false,
            node: only,
            when: When::Now,
            minutes: "60".into(),
            from: "20:00".into(),
            to: "06:00".into(),
            busy: false,
            wrong: None,
            number,
        }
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
        let (Some(node), false) = (self.node, self.busy) else {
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
        let (studies, number) = (self.studies.clone(), self.number);
        let library = common.library.clone();
        common.link.ask(move |service, post| {
            let queue = || -> Result<(), String> {
                let mut images = Vec::new();
                for study in &studies {
                    let files = library.study_files(*study).map_err(|e| e.to_string())?;
                    images.extend(files.iter().map(|f| f.image));
                }
                let job = service.send_images(&images, node, when);
                job.map(drop).map_err(|e| e.to_string())
            };
            post.send(Answer::Send(number, Step::Queued(queue())));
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
        let n = self.found.map_or(self.studies.len(), |f| f.0);
        let studies = count(n, "study", "studies");
        title(ui, &format!("Send {studies}"));
        if let Some((_, files)) = self.found {
            ui.colored_label(theme::DIM, count(files as usize, "file", "files"));
        }
        if self.mixed {
            let text = "Different patients are merged here, and the original studies are sent, each \
                        with its own patient and date.";
            ui.label(RichText::new(text).color(theme::WARN));
        }
        let (mut close, mut export) = (false, false);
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
            if common.is_plain(node) {
                let text =
                    "This connection is not encrypted. Names and images can be read on the way.";
                ui.label(RichText::new(text).color(theme::WARN));
            }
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
        hint(ui, crate::roi::NOTE_ON_SENDING);
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            close |= button(ui, "Cancel", !self.busy).clicked();
            let text = match self.node {
                Some(node) => format!("Send {studies} to {}", common.node_name(node)),
                None => format!("Send {studies}"),
            };
            let ready = self.node.is_some() && !self.busy && self.found.is_some_and(|f| f.1 > 0);
            if main_button(ui, &text, ready).clicked() {
                self.send(common);
            }
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            hint(ui, "To give images away without the patient:");
            if button(ui, "De-identified copies…", !self.busy).clicked() {
                export = true;
            }
        });
        match (export, close) {
            (true, _) => Next::Export,
            (_, true) => Next::Close,
            _ => Next::Stay,
        }
    }
}
