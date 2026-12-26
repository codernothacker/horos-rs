//! Comments and the status, changed where they are in the list.

use super::table::{Column, focus_id};
use super::{Browser, Services, words};
use crate::look;
use eframe::egui::{
    self, Id, Key, Modifiers, Popup, PopupAnchor, PopupKind, Rect, Response, Ui, UiBuilder, pos2,
    vec2,
};
use viewer_library::{StudyId, StudyRow, StudyStatus};

/// So wide is the field at least, also in a narrow column.
const LEAST: f32 = 240.0;
/// A line that is not drawn for so many rounds was scrolled away.
const AWAY: u32 = 10;

/// A comment that is being written in its cell.
struct Edit {
    study: StudyId,
    /// 1 is the comment itself, and 2 to 4 are the others.
    number: u32,
    text: String,
    before: String,
    /// Not drawn yet, so it has no focus.
    fresh: bool,
    /// Rounds since the line was drawn last.
    away: u32,
}

/// A click on a cell of the study that was selected already. It may still become a double click.
struct Second {
    study: StudyId,
    column: Column,
    at: f64,
}

#[derive(Default)]
pub struct InPlace {
    /// Something was written until the end, and is being saved.
    last_text: bool,
    edit: Option<Edit>,
    second: Option<Second>,
    /// The list had the keys when this frame began. The click itself takes them for a moment.
    pub(super) list_had_keys: bool,
    /// The study whose status is chosen, and rounds since the line was drawn last.
    status: Option<(StudyId, u32)>,
}

impl InPlace {
    /// The keys are for a text in the list.
    pub fn is_writing(&self) -> bool {
        self.edit.is_some()
    }
}

fn number(column: Column) -> Option<u32> {
    match column {
        Column::Comment => Some(1),
        Column::Comment2 => Some(2),
        Column::Comment3 => Some(3),
        Column::Comment4 => Some(4),
        _ => None,
    }
}

fn comment(row: &StudyRow, number: u32) -> &str {
    match number {
        1 => &row.comment,
        n => &row.more_comments[n as usize - 2],
    }
}

impl Browser {
    /// For F2: the comment of the study with the focus. Of several studies, and where there is
    /// no column for it, in the dialog.
    pub(super) fn write_comment(&mut self) {
        let shown = self.columns.iter().any(|c| c.column == Column::Comment);
        let one = self.selection.focus().filter(|(_, study)| {
            shown && self.on_series.is_none() && self.selection.ids() == [*study]
        });
        match one {
            Some((index, study)) => {
                self.reveal(index);
                self.write_in_cell(study, 1);
            }
            None => self.edit_comment(),
        }
    }

    fn write_in_cell(&mut self, study: StudyId, number: u32) {
        let row = self.known(study);
        // One line has no room for more.
        let Some(before) = row
            .map(|r| comment(r, number).to_owned())
            .filter(|c| !c.contains('\n'))
        else {
            return self.edit_comment_from(number);
        };
        self.in_place.edit = Some(Edit {
            study,
            number,
            text: before.clone(),
            before,
            fresh: true,
            away: 0,
        });
    }

    /// Whether a click on this study would be the second one.
    pub(super) fn is_alone(&self, study: StudyId) -> bool {
        self.on_series.is_none() && self.selection.ids() == [study] && self.in_place.list_had_keys
    }

    /// After the line has taken its clicks.
    pub(super) fn second_click(
        &mut self,
        ui: &Ui,
        response: &Response,
        study: StudyId,
        was_alone: bool,
        cells: &[(Column, Rect)],
    ) {
        if response.double_clicked() || response.dragged() || response.secondary_clicked() {
            self.in_place.second = None;
        } else if response.clicked() {
            let plain = ui.input(|i| i.modifiers.is_none());
            let at = response.interact_pointer_pos();
            let column = cells
                .iter()
                .find(|c| at.is_some_and(|p| c.1.contains(p)))
                .map(|c| c.0)
                .filter(|c| number(*c).is_some() || *c == Column::Status);
            self.in_place.second = column.filter(|_| was_alone && plain).map(|column| Second {
                study,
                column,
                at: ui.input(|i| i.time),
            });
        }
        let Some(second) = self.in_place.second.as_ref().filter(|s| s.study == study) else {
            return;
        };
        let pause = ui.ctx().options(|o| o.input_options.max_double_click_delay);
        let left = second.at + pause - ui.input(|i| i.time);
        if left >= 0.0 {
            let left = std::time::Duration::from_secs_f64(left + 0.01);
            ui.ctx().request_repaint_after(left);
            return;
        }
        let column = second.column;
        self.in_place.second = None;
        // Another study may have been selected with the keys.
        if !self.is_alone(study) {
            return;
        }
        match number(column) {
            Some(number) => self.write_in_cell(study, number),
            None => self.in_place.status = Some((study, 0)),
        }
    }

    /// Over the line of the study.
    pub(super) fn in_place_ui(&mut self, ui: &mut Ui, study: StudyId, cells: &[(Column, Rect)]) {
        if self.in_place.status.is_some_and(|s| s.0 == study) {
            let cell = cells.iter().find(|c| c.0 == Column::Status);
            self.status_menu(ui, study, cell.map(|c| c.1));
        }
        if self.in_place.edit.as_ref().is_none_or(|e| e.study != study) {
            return;
        }
        let Some(mut edit) = self.in_place.edit.take() else {
            return;
        };
        let cell = cells.iter().find(|c| number(c.0) == Some(edit.number));
        let Some((_, cell)) = cell else {
            // The column is out of sight at the side.
            match edit.fresh {
                true => self.edit_comment_from(edit.number),
                false => self.save_edit(edit),
            }
            return;
        };
        let seen = ui.clip_rect();
        let width = cell.width().max(LEAST).min(seen.width());
        let left = cell.left().min(seen.right() - width).max(seen.left());
        let place = Rect::from_min_size(pos2(left, cell.top()), vec2(width, cell.height()));
        let mut child = ui.new_child(UiBuilder::new().max_rect(place));
        let field = egui::TextEdit::singleline(&mut edit.text)
            .id(Id::unique("comment-in-the-list"))
            .font(look::text(self.rows.text(), look::Weight::Medium))
            .margin(vec2(6.0, 0.0))
            .min_size(place.size())
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(width);
        let field = child.add(field);
        ui.ctx().accesskit_node_builder(field.id, |node| {
            node.set_label("Comments of the study");
        });
        let back = std::mem::take(&mut edit.away) > 2;
        if std::mem::take(&mut edit.fresh) || back {
            field.request_focus();
        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
            // As it was.
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            ui.memory_mut(|m| m.request_focus(focus_id()));
            return;
        } else if !field.has_focus() {
            // The same key would open the study.
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                ui.memory_mut(|m| m.request_focus(focus_id()));
            }
            self.save_edit(edit);
            return;
        }
        self.in_place.edit = Some(edit);
    }

    /// The program ends, or another library is opened. What is being written goes into the
    /// library that it was written for, and [`Self::is_saving_text`] says when it is there.
    pub fn save_writing(&mut self, services: Services) {
        if let Some(edit) = self.in_place.edit.take() {
            self.save_edit(edit);
            self.in_place.last_text = !self.jobs.is_empty();
            self.start_jobs(services);
        }
    }

    /// For `--flow`: a comment is being written in its cell.
    pub fn is_writing(&self) -> bool {
        self.in_place.is_writing()
    }

    pub fn is_saving_text(&self) -> bool {
        self.in_place.last_text && !self.changes.is_empty()
    }

    fn save_edit(&mut self, edit: Edit) {
        let text = edit.text.trim().to_owned();
        if text == edit.before.trim() {
            return;
        }
        let number = edit.number;
        self.change_all(
            "comment",
            vec![edit.study],
            move |library, id| match number {
                1 => library.set_study_comment(id, &text),
                n => library.set_more_comment(id, n, &text),
            },
        );
    }

    fn status_menu(&mut self, ui: &Ui, study: StudyId, cell: Option<Rect>) {
        let now = self.known(study).map(|r| r.status);
        let (mut open, mut chosen) = (cell.is_some(), None);
        if let Some(cell) = cell {
            let id = Id::unique("status-in-the-list");
            let anchor = PopupAnchor::ParentRect(cell);
            Popup::new(id, ui.ctx().clone(), anchor, ui.layer_id())
                .kind(PopupKind::Menu)
                .open_bool(&mut open)
                .show(|ui| {
                    ui.set_min_width(140.0);
                    for status in StudyStatus::ALL {
                        let on = now == Some(status);
                        if ui.selectable_label(on, words::status(status)).clicked() {
                            chosen = Some(status);
                        }
                    }
                });
        }
        if let Some(status) = chosen {
            open = false;
            if now != Some(status) {
                self.change_all("status", vec![study], move |library, id| {
                    library.set_status(id, status)
                });
            }
        }
        self.in_place.status = open.then_some((study, 0));
    }

    /// What was written is kept, also when the list was scrolled or another page is shown.
    pub(super) fn follow_edit(&mut self) {
        // The lines may be on their way.
        if !self.settled() {
            return;
        }
        if let Some((_, away)) = &mut self.in_place.status {
            *away += 1;
            if *away > AWAY {
                self.in_place.status = None;
            }
        }
        if let Some(edit) = &mut self.in_place.edit {
            edit.away += 1;
            if edit.away > AWAY
                && let Some(edit) = self.in_place.edit.take()
            {
                self.save_edit(edit);
            }
        }
    }
}
