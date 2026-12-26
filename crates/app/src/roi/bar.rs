//! The bar with the tools, and what it says about saving.

use super::icons::{Measure, NoTool, Redo, ToolIcon, Undo};
use super::{Leaving, Rois, Settings};
use crate::look::search;
use crate::{keys, theme, toolbar};
use eframe::egui::{self, Button, Color32, DragValue, Key, Modifiers, Ui};
use viewer_roi_tools::{Radius, Tool};

/// All tools with their names and keys, in the order of the bar.
pub const TOOLS: [(Tool, &str, (Modifiers, Key)); 17] = [
    (
        Tool::Select,
        "Select and move ROIs",
        (Modifiers::NONE, Key::M),
    ),
    (Tool::Length, "Length", (Modifiers::NONE, Key::L)),
    (Tool::Arrow, "Arrow", (Modifiers::NONE, Key::W)),
    (Tool::Angle, "Angle", (Modifiers::NONE, Key::A)),
    (Tool::Cobb, "Cobb angle", (Modifiers::NONE, Key::Y)),
    (Tool::Axis, "Bone axis", (Modifiers::SHIFT, Key::A)),
    (
        Tool::Perpendicular,
        "Perpendicular distance",
        (Modifiers::SHIFT, Key::L),
    ),
    (Tool::Rect, "Rectangle", (Modifiers::NONE, Key::Q)),
    (Tool::Oval, "Oval", (Modifiers::NONE, Key::C)),
    (
        Tool::ClosedPolygon,
        "Closed polygon",
        (Modifiers::NONE, Key::G),
    ),
    (Tool::OpenPolygon, "Open polygon", (Modifiers::NONE, Key::U)),
    (Tool::Pencil, "Pencil", (Modifiers::NONE, Key::D)),
    (Tool::Point, "Point", (Modifiers::NONE, Key::X)),
    (Tool::Text, "Text", (Modifiers::NONE, Key::T)),
    (Tool::Brush, "Brush", (Modifiers::NONE, Key::B)),
    (Tool::Eraser, "Eraser", (Modifiers::NONE, Key::E)),
    // R alone in Horos, which is "Reset" here.
    (Tool::Repulsor, "Repulsor", (Modifiers::SHIFT, Key::R)),
];

/// As in the hints and menus, before the user has changed any.
pub fn usual_key((modifiers, key): (Modifiers, Key)) -> String {
    keys::Chord::new(modifiers, key).saved()
}

/// How to use a tool.
fn help(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => {
            "Drag an ROI or its points. Alt-click adds or removes a point. Shift selects several."
        }
        Tool::Length => "Drag from end to end. Shift: multiples of 45 degrees.",
        Tool::Arrow => "Drag from the head to the tail.",
        Tool::Angle => "Three clicks, the corner second.",
        Tool::Cobb => "Four clicks, two for each line.",
        Tool::Axis => {
            "Four clicks around the bone: two for one end, two for the other. The axes go through \
             the middles of the sides."
        }
        Tool::Perpendicular => {
            "Drag the line A. B and C stand on it, and their ends can be moved. A click makes one of \
             a usual size."
        }
        Tool::Rect => "Drag from corner to corner. Then Shift: square, Alt: from the centre.",
        Tool::Oval => "Drag from the centre. Then Shift: circle, Alt: from corner to corner.",
        Tool::ClosedPolygon | Tool::OpenPolygon => {
            "Click for every point. Double-click or Enter ends it."
        }
        Tool::Pencil => "Drag along the outline.",
        Tool::Point => "Click.",
        Tool::Text => "Click, then write in the field above.",
        Tool::Brush => "Paint. Ctrl or Cmd on something painted erases. Shift paints another ROI.",
        Tool::Eraser => "Erase from brushes. Ctrl or Cmd on something painted paints.",
        Tool::Repulsor => {
            "Drag near a line, a polygon or a pencil outline to push it away. The further from it \
             you begin, the larger the circle."
        }
    }
}

impl Rois {
    /// Among the tools for the mouse. True when the settings changed.
    pub fn button(&mut self, ui: &mut Ui, settings: &mut Settings) -> bool {
        let on = self.tool.is_some();
        let hint = "Measure and draw ROIs (M)";
        if toolbar::cell(ui, Measure, on, hint).clicked() {
            self.set_tool((!on).then_some(Tool::Select));
        }
        let before = settings.clone();
        toolbar::arrow(ui, "ROI", |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (tool, name, key) in TOOLS {
                    let button = Button::selectable(self.tool == Some(tool), name);
                    if ui
                        .add(button.shortcut_text(keys::instead_of(&usual_key(key)).into_owned()))
                        .clicked()
                    {
                        self.set_tool(Some(tool));
                        ui.close();
                    }
                }
                ui.separator();
                self.entries(ui, settings);
            });
        });
        *settings != before
    }

    fn entries(&mut self, ui: &mut Ui, settings: &mut Settings) {
        let on = self.tool.is_some();
        let (what, enabled) = if on {
            ("ROIs", self.can_edit())
        } else {
            ("the view", true)
        };
        for (name, key, back) in [("Undo", "undo", true), ("Redo", "redo", false)] {
            let button = Button::new(format!("{name} on {what}")).shortcut_text(keys::of(key));
            if ui.add_enabled(enabled, button).clicked() {
                self.undo_asked = Some(back);
                ui.close();
            }
        }
        ui.separator();
        ui.checkbox(&mut settings.shown, "Show ROIs");
        ui.checkbox(&mut settings.values, "Show values");
        search::sub(ui, "Texts beside ROIs", |ui| Self::text_menu(ui, settings));
        ui.separator();
        self.commands(ui, settings);
    }

    /// Undo or redo chosen in the menu, for ROIs or for the view.
    pub fn take_undo(&mut self) -> Option<bool> {
        self.undo_asked.take()
    }

    /// What the user has to know while the bar with the tools is not there.
    pub fn unsaved_mark(&mut self, ui: &mut Ui) {
        if self.tool.is_none() && self.is_unsaved() {
            let (text, color) = self.save_state();
            theme::chip(ui, text, color);
        }
    }

    fn save_state(&self) -> (&'static str, Color32) {
        if self.save_problem.is_some() {
            ("ROIs not saved", theme::ERROR)
        } else if self.saving.is_some() {
            ("Saving ROIs", theme::WARN)
        } else if self.is_unsaved() {
            ("ROIs not saved yet", theme::WARN)
        } else {
            ("ROIs saved", theme::DIM)
        }
    }

    /// The lines with the tools and with the properties. They keep their height, so that the
    /// image does not move under the pointer. True when the settings changed.
    pub fn bar(&mut self, ui: &mut Ui, settings: &mut Settings) -> bool {
        let before = settings.clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // A word goes to the next line as a whole.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            if theme::tool(ui, NoTool, false, "Window and pan again (Esc)").clicked() {
                self.set_tool(None);
            }
            for (tool, name, key) in TOOLS {
                let on = self.tool == Some(tool);
                let hint = format!("{name} ({})", usual_key(key));
                let button = theme::tool(ui, ToolIcon(tool), on, &hint);
                if button.on_hover_text(help(tool)).clicked() {
                    self.set_tool(Some(tool));
                }
            }
            theme::gap(ui);
            let (undo, redo) = self.document.steps();
            ui.add_enabled_ui(self.can_edit(), |ui| {
                ui.add_enabled_ui(undo > 0 || self.editor.is_active(), |ui| {
                    if theme::tool(ui, Undo, false, "Undo on ROIs").clicked() {
                        self.undo(true);
                    }
                });
                ui.add_enabled_ui(redo > 0, |ui| {
                    if theme::tool(ui, Redo, false, "Redo on ROIs").clicked() {
                        self.undo(false);
                    }
                });
            });
            theme::gap(ui);
            let brush = matches!(self.tool, Some(Tool::Brush | Tool::Eraser));
            ui.add_enabled_ui(brush, |ui| {
                let field = DragValue::new(&mut settings.brush)
                    .range(0.5..=200.0)
                    .speed(0.1)
                    .max_decimals(1)
                    .prefix("Brush ")
                    .suffix(" px");
                ui.add(field).on_hover_text("Radius in pixels of the image");
            });
            theme::gap(ui);
            let (text, color) = self.save_state();
            let chip = theme::chip(ui, text, color);
            if let Some(why) = &self.save_problem {
                chip.on_hover_text(why);
            }
        });
        self.properties(ui, settings);
        self.take_settings(settings);
        *settings != before
    }

    /// For new ROIs.
    pub fn take_settings(&mut self, settings: &Settings) {
        let own = &mut self.editor.settings;
        own.style = settings.style();
        if settings.color_in_turn {
            // Counted only after a change, as there may be many.
            let now = self.document.revision();
            if self.counted.is_none_or(|c| c.0 != now) {
                let document = &self.document;
                let all = document.images().map(|i| document.rois(i).count()).sum();
                self.counted = Some((now, all));
            }
            let there = self.counted.map_or(0, |c| c.1);
            own.style.color = super::settings::color_in_turn(there);
        }
        let radius = settings.brush;
        let radius = if radius.is_finite() { radius } else { 5.0 };
        own.brush = Radius::Pixels(radius.clamp(0.5, 200.0));
        if own.text.is_empty() {
            own.text = "Text".into();
        }
    }

    /// An ROI is begun and not finished, or moved.
    pub fn is_drawing(&self) -> bool {
        self.editor.is_active()
    }

    /// The mouse makes ROIs, or one is moved.
    pub fn draws_with_tool(&self) -> bool {
        self.is_drawing() || self.tool.is_some_and(|t| t != Tool::Select)
    }

    /// A text was put on the image, and its field in the bar gets the keyboard.
    pub fn is_to_be_written(&self) -> bool {
        self.form.is_to_be_written()
    }

    /// The end of a tab or of the program needs an answer.
    pub fn leaving_question(&mut self, ui: &Ui) {
        if !self.asks() {
            return;
        }
        let program = self.leaving == Some(Leaving::Program);
        egui::Modal::new(ui.scope_id().with("leaving")).show(ui.ctx(), |ui| {
            ui.set_max_width(460.0);
            ui.heading("The ROIs of this study are not saved");
            ui.add_space(4.0);
            let mut again = None;
            if let Some(why) = &self.save_problem {
                ui.label(format!("They could not be saved: {why}."));
                again = Some("Try again");
            } else if self.conflict.is_some() {
                ui.label("There are several versions, and the one drawn here was never saved.");
                again = Some("Save the version on the screen");
            } else {
                ui.label(self.left_out_text());
                again = again.or(Some("Save without them"));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if let Some(text) = again
                    && ui.button(text).clicked()
                {
                    self.choose();
                    self.left_out_accepted = true;
                    self.save_problem = None;
                }
                if ui.button("Close without saving").clicked() {
                    self.give_up();
                }
                // The program has already ended other work.
                if !program && ui.button("Do not close").clicked() {
                    self.leaving = None;
                }
            });
        });
    }
}
