//! "Another patient?": a study is to be opened, and the library has another patient for it than
//! the node says, or none at all. Both are shown side by side, and a person decides.

use super::Answer;
use super::widgets::{button, count, hint, title, warn};
use crate::browser::date;
use crate::theme;
use eframe::egui::{
    self, Color32, Frame, Grid, Id, Key, Modal, Modifiers, RichText, ScrollArea, Stroke, Ui,
};
use viewer_library::{Library, StudyId, display_name};
use viewer_pacs::{Copies, Filed, NodeId, PatientKey, RetrieveRequest};

/// What the node says about a study, and what the library has with its UID.
#[derive(Clone, Debug)]
pub struct Doubt {
    pub node: NodeId,
    pub node_name: String,
    /// The study as the node has it, with its patient.
    pub what: RetrieveRequest,
    pub filed: Vec<Filed>,
}

/// What happens with the question.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Next {
    Stay,
    Close,
    Open(StudyId),
    /// The files on the node may have been corrected.
    Retrieve,
}

/// On another thread: the study, when it surely is the one of this patient.
pub fn look(library: &Library, what: RetrieveRequest, node: NodeId, node_name: String) -> Answer {
    let Ok(filed) = Copies::filed(library, &what.study_instance_uid) else {
        return Answer::Trouble("The library cannot be read.".into());
    };
    let wanted = what.patient.clone().unwrap_or_default();
    let copies = Copies::of(&filed, Some(&wanted));
    match copies.own {
        Some(study) if copies.is_sure() => Answer::Local(study),
        None if filed.is_empty() => {
            Answer::Trouble("This study is not in the library any more.".into())
        }
        _ => Answer::Doubt(Doubt {
            node,
            node_name,
            what,
            filed,
        }),
    }
}

/// Name, ID and birth date.
fn lines(patient: &PatientKey) -> [String; 3] {
    let none = |s: String| if s.is_empty() { "none".into() } else { s };
    [
        none(display_name(&patient.name)),
        none(patient.id.clone()),
        none(date(&patient.birth_date)),
    ]
}

impl Doubt {
    pub fn ui(&self, ctx: &egui::Context) -> Next {
        let screen = ctx.content_rect().size();
        let modal = Modal::new(Id::unique("doubt-dialog"))
            .backdrop_color(Color32::from_black_alpha(130))
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .stroke(Stroke::new(1.0, theme::LINE))
                    .corner_radius(theme::RADIUS)
                    .inner_margin(16),
            )
            .show(ctx, |ui| {
                ui.set_width(560.0_f32.min(screen.x - 56.0));
                ScrollArea::vertical()
                    .max_height(screen.y - 120.0)
                    .show(ui, |ui| self.content(ui))
                    .inner
            });
        let escape =
            modal.is_top_modal && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        match modal.inner {
            Next::Stay if escape => Next::Close,
            next => next,
        }
    }

    fn content(&self, ui: &mut Ui) -> Next {
        ui.spacing_mut().item_spacing.y = 8.0;
        title(ui, "Another patient?");
        warn(
            ui,
            "The library has this study with other data of the patient than the node names, or \
             with too little to be sure. Compare them before you open it.",
        );
        let mut next = Next::Stay;
        let node = lines(&self.what.patient.clone().unwrap_or_default());
        for filed in &self.filed {
            let here = lines(&filed.patient);
            let id = ("doubt", filed.study.0);
            Grid::new(id)
                .num_columns(3)
                .spacing([20.0, 6.0])
                .show(ui, |ui| {
                    ui.label("");
                    ui.colored_label(theme::DIM, format!("On {}", self.node_name));
                    ui.colored_label(theme::DIM, "In the library");
                    ui.end_row();
                    for (i, name) in ["Name", "Patient ID", "Birth date"].into_iter().enumerate() {
                        ui.colored_label(theme::DIM, name);
                        let color = if node[i] == here[i] {
                            theme::TEXT
                        } else {
                            theme::WARN
                        };
                        for text in [&node[i], &here[i]] {
                            ui.label(RichText::new(text).color(color));
                        }
                        ui.end_row();
                    }
                });
            ui.horizontal(|ui| {
                if button(ui, "Open anyway", true).clicked() {
                    next = Next::Open(filed.study);
                }
                let images = count(filed.images as usize, "image", "images");
                ui.colored_label(theme::DIM, format!("{images} in the library"));
            });
        }
        hint(ui, "Opening it changes nothing in the library.");
        ui.horizontal(|ui| {
            if button(ui, "Cancel", true).clicked() {
                next = Next::Close;
            }
            let again = button(ui, "Retrieve again", true);
            let why = "For a study that was corrected on the node. What is here stays here.";
            if again.on_hover_text(why).clicked() {
                next = Next::Retrieve;
            }
        });
        next
    }
}
