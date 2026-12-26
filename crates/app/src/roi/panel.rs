//! Name, text and look of the selected ROIs, or of new ones.

use super::{Names, Rois, Settings};
use crate::theme;
use eframe::egui::{self, Button, DragValue, TextEdit, Ui};
use std::sync::Arc;
use viewer_roi::{Roi, Shape};
use viewer_roi_tools::{Change, RoiId, edit};

/// Changes that are not in the document yet, because somebody is typing or dragging.
#[derive(Default)]
pub struct Form {
    now: Option<Draft>,
    /// The field for the text, or the name, gets the keyboard.
    write: bool,
}

struct Draft {
    ids: Vec<RoiId>,
    base: Arc<Roi>,
    roi: Roi,
}

impl Form {
    /// Something was typed that the document does not have.
    pub fn is_open(&self) -> bool {
        self.now.as_ref().is_some_and(|d| d.roi != *d.base)
    }

    pub fn close(&mut self) {
        self.now = None;
        self.write = false;
    }

    /// The user wants to write next.
    pub fn write(&mut self) {
        self.write = true;
    }
}

/// The properties that differ between two states of one ROI, given to another.
fn take(from: (&Roi, &Roi), to: &Roi) -> Roi {
    let (old, new) = from;
    let mut to = to.clone();
    if let (Shape::Text { text: a, .. }, Shape::Text { text: b, .. }) = (&old.shape, &new.shape)
        && a != b
        && let Shape::Text { text, .. } = &mut to.shape
    {
        text.clone_from(b);
    }
    if old.name != new.name {
        to.name.clone_from(&new.name);
    }
    if old.comments != new.comments {
        to.comments.clone_from(&new.comments);
    }
    if old.color != new.color {
        to.color = new.color;
    }
    if old.opacity != new.opacity {
        to.opacity = new.opacity;
    }
    if old.thickness != new.thickness {
        to.thickness = new.thickness;
    }
    if old.smooth != new.smooth {
        to.smooth = new.smooth;
    }
    if old.locked != new.locked {
        to.locked = new.locked;
    }
    to
}

fn can_be_smooth(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::ClosedPolygon(_) | Shape::OpenPolygon(_) | Shape::Pencil(_)
    )
}

impl Rois {
    /// What was typed goes into the document, as one step.
    pub(super) fn finish_form(&mut self) {
        let Some(draft) = self.form.now.take() else {
            return;
        };
        if draft.roi == *draft.base || !self.can_edit_form() {
            return;
        }
        let locks = draft.roi.locked != draft.base.locked;
        let changes = draft.ids.iter().filter_map(|id| {
            let roi = self.document.get(*id)?;
            let new = take((&draft.base, &draft.roi), roi);
            (new != **roi && (locks || !roi.locked))
                .then_some(Change::Replace { id: *id, roi: new })
        });
        let changes: Vec<Change> = changes.collect();
        if !changes.is_empty() {
            // Refused only when the ROI is gone.
            let _ = self.document.apply(changes);
        }
    }

    /// Also at the very end of the program.
    fn can_edit_form(&self) -> bool {
        self.loaded && !self.locked && self.conflict.is_none()
    }

    /// One line, always of the same height.
    pub(super) fn properties(&mut self, ui: &mut Ui, settings: &mut Settings) {
        let ids: Vec<RoiId> = self.editor.selection().iter().copied().collect();
        let first = ids.first().and_then(|id| self.document.get(*id)).cloned();
        let same =
            |d: &Draft| d.ids == ids && first.as_ref().is_some_and(|f| Arc::ptr_eq(f, &d.base));
        if !self.form.now.as_ref().is_some_and(same) {
            self.finish_form();
            let first = ids.first().and_then(|id| self.document.get(*id));
            self.form.now = first.map(|base| Draft {
                ids: ids.clone(),
                roi: Roi::clone(base),
                base: Arc::clone(base),
            });
        }
        let enabled = self.can_edit();
        // Also when nothing is selected any more, or a later ROI would get the keyboard.
        let write = std::mem::take(&mut self.form.write);
        let mut done = false;
        let mut delete = false;
        egui::ScrollArea::horizontal()
            .id_salt("roi-properties")
            .max_height(theme::CONTROL)
            .show(ui, |ui| {
                ui.set_min_height(theme::CONTROL);
                ui.horizontal(|ui| match &mut self.form.now {
                    None => new_ones(ui, settings),
                    Some(draft) => {
                        ui.add_enabled_ui(enabled, |ui| {
                            (done, delete) = fields(ui, draft, write);
                        });
                    }
                });
            });
        if done {
            self.finish_form();
        }
        if delete {
            self.finish_form();
            let removed = edit::remove(&mut self.document, &ids);
            if let (Err(why), Some(at)) = (removed, ui.input(|i| i.pointer.latest_pos())) {
                let now = ui.input(|i| i.time);
                self.refuse(why, at, now);
            }
        }
    }
}

/// Whether what was entered is complete, and whether the ROIs are to be deleted.
fn fields(ui: &mut Ui, draft: &mut Draft, write: bool) -> (bool, bool) {
    let roi = &mut draft.roi;
    let mut typing = false;
    let several = draft.ids.len();
    if several > 1 {
        ui.label(format!("{several} ROIs"));
    }
    let locked = roi.locked;
    let mut delete = false;
    ui.add_enabled_ui(!locked, |ui| {
        let is_text = matches!(roi.shape, Shape::Text { .. });
        if let Shape::Text { text, .. } = &mut roi.shape {
            let field = TextEdit::singleline(text)
                .hint_text("Text")
                .desired_width(160.0);
            let field = ui.add(field);
            if write {
                field.request_focus();
            }
            typing |= field.has_focus();
            field.on_hover_text("Text on the image");
        }
        let name = TextEdit::singleline(&mut roi.name)
            .hint_text("Name")
            .desired_width(110.0);
        let name = ui.add(name);
        if write && !is_text {
            name.request_focus();
        }
        typing |= name.has_focus();
        name.on_hover_text("Name");
        let comment = TextEdit::singleline(&mut roi.comments);
        let comment = ui.add(comment.hint_text("Comment").desired_width(140.0));
        typing |= comment.has_focus();
        comment.on_hover_text("Comment");
        let smooth = can_be_smooth(&roi.shape).then_some(&mut roi.smooth);
        look(ui, &mut roi.color, &mut roi.thickness, &mut roi.opacity);
        if let Some(smooth) = smooth {
            let mut on = smooth.unwrap_or(true);
            if ui.checkbox(&mut on, "Smooth").changed() {
                *smooth = Some(on);
            }
        }
        delete = ui
            .add(Button::new("Delete").shortcut_text("Del"))
            .on_hover_text("Delete the selected ROIs")
            .clicked();
    });
    ui.checkbox(&mut roi.locked, "Locked");
    // A drag or a choice of colour is one step, however long it takes.
    let busy = typing || ui.input(|i| i.pointer.any_down()) || egui::Popup::is_any_open(ui.ctx());
    (!busy && draft.roi != *draft.base, delete)
}

fn new_ones(ui: &mut Ui, settings: &mut Settings) {
    ui.label("New ROIs");
    look(
        ui,
        &mut settings.color,
        &mut settings.thickness,
        &mut settings.opacity,
    );
    ui.checkbox(&mut settings.smooth, "Smooth")
        .on_hover_text("Polygons and pencil as curves through their points");
    let names = [
        (Names::None, "No name"),
        (Names::Numbered, "Kind and number"),
        (Names::Own, "This name:"),
    ];
    let now = names.iter().find(|n| n.0 == settings.names);
    egui::ComboBox::from_id_salt("names of new ROIs")
        .selected_text(now.map_or("", |n| n.1))
        .show_ui(ui, |ui| {
            for (names, text) in names {
                ui.selectable_value(&mut settings.names, names, text);
            }
        })
        .response
        .on_hover_text("What new ROIs are called, such as \"Oval 1\"");
    if settings.names == Names::Own {
        let name = TextEdit::singleline(&mut settings.name);
        ui.add(name.hint_text("Name").desired_width(110.0));
    }
}

fn look(ui: &mut Ui, color: &mut [f32; 3], thickness: &mut f32, opacity: &mut f32) {
    // Shown as the bytes that are drawn.
    let mut bytes = color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    if ui.color_edit_button_srgb(&mut bytes).changed() {
        *color = bytes.map(|b| f32::from(b) / 255.0);
    }
    let line = DragValue::new(thickness).range(0.5..=20.0).speed(0.05);
    ui.add(line.max_decimals(1).prefix("Line "))
        .on_hover_text("Thickness of the line");
    let mut percent = *opacity * 100.0;
    let field = DragValue::new(&mut percent).range(5.0..=100.0).speed(0.5);
    let field = field.max_decimals(0).prefix("Opacity ").suffix(" %");
    if ui.add(field).changed() {
        *opacity = percent / 100.0;
    }
}
