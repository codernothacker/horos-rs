//! Dialogs. There is one at a time, and the list does not react while it is open.

use super::albums::{DeleteAlbum, NameDialog, SmartDialog};
use super::autoclean::CleanDialog;
use super::changes::CommentDialog;
use super::decide::DecideDialog;
use super::delete::DeleteDialog;
use super::merge::{MergeDialog, PartsDialog};
use super::papers::PapersDialog;
use super::{Browser, BrowserContext};
use crate::theme;
use eframe::egui::{self, Button, Color32, Frame, Id, Key, Modal, Modifiers, RichText, Stroke, Ui};

pub enum Dialog {
    Name(NameDialog),
    Smart(Box<SmartDialog>),
    DeleteAlbum(DeleteAlbum),
    Comment(CommentDialog),
    Delete(DeleteDialog),
    Decide(DecideDialog),
    Clean(CleanDialog),
    Papers(PapersDialog),
    Merge(MergeDialog),
    Parts(PartsDialog),
}

impl Dialog {
    fn width(&self) -> f32 {
        match self {
            Self::Name(_) | Self::DeleteAlbum(_) => 400.0,
            Self::Comment(_) => 460.0,
            Self::Delete(_) | Self::Papers(_) | Self::Parts(_) => 560.0,
            Self::Merge(_) => 720.0,
            Self::Smart(_) => 640.0,
            Self::Clean(_) => 680.0,
            Self::Decide(_) => 900.0,
        }
    }
}

/// What the user has chosen in a dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Asked {
    /// Nothing yet.
    Open,
    Cancel,
    Yes,
}

/// Shows where Enter goes.
fn mark_focus(ui: &Ui, button: &egui::Response) {
    if button.has_focus() {
        let line = Stroke::new(1.0, theme::ACCENT);
        let inside = egui::StrokeKind::Inside;
        ui.painter()
            .rect_stroke(button.rect, theme::RADIUS, line, inside);
    }
}

/// The buttons at the end of a dialog. "Cancel" comes first and has the focus from the start,
/// so that Enter does no harm. `focused` says that this was done, or is not wanted.
pub fn choose(ui: &mut Ui, yes: &str, ready: bool, harmful: bool, focused: &mut bool) -> Asked {
    ui.horizontal(|ui| {
        let size = egui::vec2(84.0, theme::CONTROL);
        let cancel = ui.add(Button::new("Cancel").min_size(size));
        if !std::mem::replace(focused, true) {
            cancel.request_focus();
        }
        mark_focus(ui, &cancel);
        let color = if harmful { theme::ERROR } else { theme::TEXT };
        let line = if harmful { theme::ERROR } else { theme::DIM };
        let button = Button::new(RichText::new(yes).color(color))
            .stroke(Stroke::new(1.0, line))
            .min_size(size);
        let yes = ui.add_enabled(ready, button);
        match () {
            _ if cancel.clicked() => Asked::Cancel,
            _ if yes.clicked() => Asked::Yes,
            _ => Asked::Open,
        }
    })
    .inner
}

/// A single button, for when there is nothing to choose.
pub fn close(ui: &mut Ui, focused: &mut bool) -> bool {
    let size = egui::vec2(84.0, theme::CONTROL);
    let button = ui.add(Button::new("Close").min_size(size));
    if !std::mem::replace(focused, true) {
        button.request_focus();
    }
    mark_focus(ui, &button);
    button.clicked()
}

/// Rows of text with the same height, of which only the visible ones are laid out.
pub fn lines<T>(ui: &mut Ui, id: &str, height: f32, rows: &[T], text: impl Fn(&T) -> String) {
    Frame::new()
        .fill(theme::WELL)
        .inner_margin(6)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(height)
                .auto_shrink([false, true])
                .show_rows(ui, 18.0, rows.len(), |ui, visible| {
                    for row in &rows[visible] {
                        let size = egui::vec2(ui.available_width(), 18.0);
                        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
                        let text = text(row);
                        let line = theme::line(ui, &text, theme::BODY, theme::TEXT, rect.width());
                        let cut = line.elided;
                        ui.painter().galley(rect.min, line, theme::TEXT);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Label, true, &text)
                        });
                        if cut {
                            response.on_hover_text(text);
                        }
                    }
                });
        });
}

impl Browser {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context, cx: &mut BrowserContext) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let screen = ctx.content_rect().size();
        let modal = Modal::new(Id::unique("list-dialog"))
            .backdrop_color(Color32::from_black_alpha(130))
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .stroke(Stroke::new(1.0, theme::LINE))
                    .corner_radius(theme::RADIUS)
                    .inner_margin(16),
            )
            .show(ctx, |ui| {
                ui.set_width(dialog.width().min(screen.x - 56.0));
                ui.set_max_height(screen.y - 56.0);
                match &mut dialog {
                    Dialog::Name(d) => d.ui(ui, self),
                    Dialog::Smart(d) => d.ui(ui, self),
                    Dialog::DeleteAlbum(d) => d.ui(ui, self),
                    Dialog::Comment(d) => d.ui(ui, self),
                    Dialog::Delete(d) => d.ui(ui, self, cx),
                    Dialog::Decide(d) => d.ui(ui, self),
                    Dialog::Clean(d) => d.ui(ui, self, cx),
                    Dialog::Papers(d) => d.ui(ui, self, cx),
                    Dialog::Merge(d) => d.ui(ui, self),
                    Dialog::Parts(d) => d.ui(ui, self),
                }
            });
        // A click beside the dialog does nothing: it would throw away what was typed.
        let escape = modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let busy = matches!(&dialog, Dialog::Decide(d) if d.busy);
        let ended = modal.inner || (escape && !busy);
        // It may have opened the next one.
        if !ended && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
        if ended {
            // An answer that is on its way is for nobody.
            self.ticket += u64::from(self.dialog.is_none());
            ctx.request_repaint();
        }
    }

    /// For the tests and `--flow`, as a click on "Cancel".
    pub fn close_dialog(&mut self) {
        self.dialog = None;
        self.ticket += 1;
    }

    pub fn asks(&self) -> bool {
        self.dialog.is_some()
    }
}
