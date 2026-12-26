//! What the keys and the mouse do, and the list of it.

use super::key_images::Many;
use super::mouse::MouseTool;
use super::toolbar::FULL_RANGE;
use super::{StudyView, SyncBy, ViewContext, ViewRequest};
use crate::feature::{FeatureTab, Kind, Request};
use crate::keys::{self, PRESETS, Scope, roi_tool};
use crate::theme;
use eframe::egui::{self, Key, Modifiers, RichText, Ui};
use std::f64::consts::FRAC_PI_2;
use viewer_engine::{
    Command, DisplayUnit, PartsBy, WindowChoice, WindowPreset, Zoom, own_windows, usual_presets,
};
use viewer_library::StudyStatus;
use viewer_roi_tools::Tool;

/// What stays a while after the key.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Switch {
    Smooth,
    Overlays,
    Shutter,
    Annotations,
    NextAnnotations,
    Propagate,
    Sync,
    Reversed,
    Round,
    NextSeries,
    AtPointer,
    FullScreen,
    Controls,
    Help,
}

#[derive(Clone, Debug)]
enum Act {
    /// Images on, or back.
    Step(i64),
    Image(Command),
    Cine,
    TrueSize,
    MeasureMonitor,
    /// Factor for the speed.
    Speed(f64),
    KeyImage,
    /// Forwards or not.
    NextKey(bool),
    /// From 0.
    Preset(usize),
    /// Of ROIs.
    Tool(Tool),
    Magnifier,
    Mouse(MouseTool),
    /// Backwards or not.
    Undo(bool),
    /// The series after the one of the active tile, or the one before.
    OtherSeries(bool),
    /// The same for all tiles.
    AllSeries(bool),
    SyncBy(SyncBy),
    MarkMany(Many),
    /// Several series as one.
    Join,
    Part,
    Split(PartsBy),
    WholeSeries,
    Matrix,
    Status(StudyStatus),
    Comments,
    Switch(Switch),
    /// Forwards or not.
    OtherPhase(bool),
    PlayPhases,
    AllPhases,
    PhasesOrRow,
    Enlarge,
    Layout(u32, u32),
    Back,
}

/// What a function of [`keys::actions`] does in a view. None for those of others.
fn act_of(id: &str) -> Option<Act> {
    let scroll = Act::Step;
    Some(match id {
        "series.before" => Act::OtherSeries(false),
        "series.next" => Act::OtherSeries(true),
        "series.before.all" => Act::AllSeries(false),
        "series.next.all" => Act::AllSeries(true),
        "image.before" => scroll(-1),
        "image.next" => scroll(1),
        "image.before_10" => scroll(-10),
        "image.next_10" => scroll(10),
        "image.first" => Act::Image(Command::GoTo(0)),
        "image.last" => Act::Image(Command::GoTo(usize::MAX)),
        "cine" => Act::Cine,
        "cine.faster" => Act::Speed(1.25),
        "cine.slower" => Act::Speed(0.8),
        "phase.before" => Act::OtherPhase(false),
        "phase.next" => Act::OtherPhase(true),
        "phase.play" => Act::PlayPhases,
        "phase.all" => Act::AllPhases,
        "phase.row" => Act::PhasesOrRow,
        "key_image" => Act::KeyImage,
        "key_image.all" => Act::MarkMany(Many::All),
        "key_image.none" => Act::MarkMany(Many::None),
        "key_image.rois" => Act::MarkMany(Many::WithRois),
        "status.none" => Act::Status(StudyStatus::Empty),
        "status.unread" => Act::Status(StudyStatus::Unread),
        "status.reviewed" => Act::Status(StudyStatus::Reviewed),
        "status.dictated" => Act::Status(StudyStatus::Dictated),
        "status.validated" => Act::Status(StudyStatus::Validated),
        "comments" => Act::Comments,
        "series.join" => Act::Join,
        "series.part" => Act::Part,
        "series.whole" => Act::WholeSeries,
        "split.time" => Act::Split(PartsBy::Time),
        "split.place" => Act::Split(PartsBy::Place),
        "split.stack" => Act::Split(PartsBy::Stack),
        "matrix" => Act::Matrix,
        "key_image.before" => Act::NextKey(false),
        "key_image.next" => Act::NextKey(true),
        "fit" => Act::Image(Command::SetZoom(Zoom::Fit)),
        "actual" => Act::Image(Command::SetZoom(Zoom::Scale(1.0))),
        "true_size" => Act::TrueSize,
        "monitor.calibrate" => Act::MeasureMonitor,
        "invert" => Act::Image(Command::ToggleInvert),
        "flip.horizontal" => Act::Image(Command::FlipHorizontal),
        "flip.vertical" => Act::Image(Command::FlipVertical),
        "rotate.right" => Act::Image(Command::Rotate(FRAC_PI_2)),
        "rotate.left" => Act::Image(Command::Rotate(-FRAC_PI_2)),
        "reset" => Act::Image(Command::Reset),
        "magnifier" => Act::Magnifier,
        "smooth" => Act::Switch(Switch::Smooth),
        "overlays" => Act::Switch(Switch::Overlays),
        "shutter" => Act::Switch(Switch::Shutter),
        "annotations" => Act::Switch(Switch::Annotations),
        "annotations.next" => Act::Switch(Switch::NextAnnotations),
        "redo" => Act::Undo(false),
        "undo" => Act::Undo(true),
        "propagate" => Act::Switch(Switch::Propagate),
        "sync" => Act::Switch(Switch::Sync),
        "sync.position" => Act::SyncBy(SyncBy::Position),
        "sync.number" => Act::SyncBy(SyncBy::Number),
        "sync.ratio" => Act::SyncBy(SyncBy::Ratio),
        "sync.relative" => Act::SyncBy(SyncBy::Relative),
        "wheel.reversed" => Act::Switch(Switch::Reversed),
        "wheel.round" => Act::Switch(Switch::Round),
        "wheel.next_series" => Act::Switch(Switch::NextSeries),
        "zoom.pointer" => Act::Switch(Switch::AtPointer),
        "enlarge" => Act::Enlarge,
        "layout.1" => Act::Layout(1, 1),
        "layout.2" => Act::Layout(1, 2),
        "layout.4" => Act::Layout(2, 2),
        "fullscreen" => Act::Switch(Switch::FullScreen),
        "controls" => Act::Switch(Switch::Controls),
        "help" => Act::Switch(Switch::Help),
        "back" => Act::Back,
        "window.file" => Act::Image(Command::SetWindow(WindowChoice::Default)),
        "window.full" => Act::Image(Command::SetWindow(WindowChoice::AutoRange)),
        "mouse.window" => Act::Mouse(MouseTool::Window),
        "mouse.move" => Act::Mouse(MouseTool::Move),
        "mouse.zoom" => Act::Mouse(MouseTool::Zoom),
        "mouse.rotate" => Act::Mouse(MouseTool::Rotate),
        "mouse.scroll" => Act::Mouse(MouseTool::Scroll),
        id => match PRESETS.iter().position(|p| *p == id) {
            Some(number) => Act::Preset(number),
            None => Act::Tool(roi_tool(id)?),
        },
    })
}

/// The groups of the list that are about a view.
const SHOWN: [&str; 6] = ["Everywhere", "Images", "View", "Window", "Mouse", "ROIs"];

const MOUSE: [(&str, &str); 20] = [
    ("Wheel", "Change the image"),
    (
        "Drag",
        "The tool chosen for the left button in the toolbar, at first the window",
    ),
    (
        "Right-drag",
        "The tool chosen for the right button, at first zoom",
    ),
    (
        "Right-click",
        "The menu of the image, or of the ROI under the pointer",
    ),
    ("Alt + drag", "Window: right widens, up raises the level"),
    ("Ctrl or Cmd + drag", "Move the image"),
    ("Middle drag", "Move the image"),
    ("Shift + drag", "Zoom"),
    ("Ctrl or Cmd + Alt + drag", "Rotate the image"),
    ("Ctrl or Cmd + wheel", "Zoom"),
    (
        "Shift + wheel",
        "Under the magnifying glass: more or less magnification",
    ),
    ("Shift + move", "The same point in all tiles"),
    (
        "Double-click",
        "One tile alone, or all again; fit with one tile",
    ),
    ("Drag a series", "Into the tile where it is dropped"),
    (
        "Drag with an ROI tool",
        "Draw. On a line, a point or the values of an ROI: change or move that one",
    ),
    (
        "Shift + drag with an ROI tool",
        "Always a new one, also on another ROI",
    ),
    (
        "Ctrl or Alt + drag with an ROI tool",
        "Beside all ROIs: move the image, or its window",
    ),
    ("Ctrl or Cmd + brush", "On something painted: erase"),
    ("Enter, Del", "End a polygon, delete a point or an ROI"),
    (
        "Copy, paste",
        "The usual keys, for ROIs while a tool is active",
    ),
];

impl super::Content {
    /// The usual ones, and those of the file.
    pub(super) fn presets(&self) -> (Vec<WindowPreset>, Vec<WindowPreset>) {
        let header = self.shown().map(|(_, f)| &f.header);
        let file = header.map(|h| h.presets.clone());
        let factor = header.and_then(|h| h.suv_factor);
        let modality = &self.row.modality;
        let mut usual = usual_presets(modality, factor);
        let gray = header.filter(|h| !h.color);
        usual.extend(gray.map_or_else(Vec::new, |h| own_windows(modality, &h.unit, factor)));
        (usual, file.unwrap_or_default())
    }

    /// Of the window that was chosen. `None` for that of the file, and for one of no name.
    pub(super) fn preset_name(&self) -> Option<String> {
        let window = match self.viewport.state().window {
            WindowChoice::Fixed(w) => w.window,
            WindowChoice::AutoRange => return Some(FULL_RANGE.into()),
            WindowChoice::Default | WindowChoice::PerFrame => return None,
        };
        let (usual, file) = self.presets();
        let mut all = usual.into_iter().chain(file);
        let name = all.find(|p| p.window() == window)?.name;
        Some(name).filter(|n| !n.trim().is_empty())
    }
}

impl StudyView {
    /// Windows that the number keys choose: usual ones for the modality, then those of the
    /// file.
    pub(super) fn presets(&self) -> (Vec<WindowPreset>, Vec<WindowPreset>) {
        self.active()
            .map_or_else(Default::default, super::Content::presets)
    }

    /// In which windows are written and typed.
    pub(super) fn window_unit(&self) -> DisplayUnit {
        let shown = self.active().and_then(super::Content::shown);
        let unit = shown.and_then(|(_, f)| DisplayUnit::of_pet(&f.header));
        unit.unwrap_or(DisplayUnit::new(None, ""))
    }

    /// A window by name, with its numbers.
    pub(super) fn preset_text(&self, p: &WindowPreset) -> String {
        let shown = self.active().and_then(super::Content::shown);
        match shown.and_then(|(_, f)| DisplayUnit::of_pet(&f.header)) {
            Some(unit) => format!("{} {}", unit.preset(p), unit.name),
            None => format!("{}   {} / {}", p.name, p.center, p.width),
        }
    }

    /// Call only when nothing else wants the keys.
    pub(super) fn keys(&mut self, ui: &Ui, cx: &mut ViewContext) {
        // Escape closes a menu first.
        if egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        for key in [Key::Escape, Key::Enter, Key::Delete, Key::Backspace] {
            let pressed = !self.help && ui.input(|i| i.key_pressed(key));
            if pressed && self.rois.key_pressed(ui, key) {
                ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            }
        }
        if self.rois.clipboard_keys(ui) {
            cx.requests.push(ViewRequest::Copy);
        }
        let idle = self.enlarged.is_none() && !cx.full_screen && !self.help;
        let help = self.help;
        let wanted = |a: &keys::Action| match a.id {
            // For somebody else.
            "back" => !idle,
            "help" => true,
            _ => !help,
        };
        for action in keys::take(ui, Scope::Viewer, wanted) {
            if let Some(act) = act_of(action.id) {
                self.act(&act, ui, cx);
            }
        }
    }

    fn act(&mut self, act: &Act, ui: &Ui, cx: &mut ViewContext) {
        match act {
            Act::Image(command) => self.apply(command.clone()),
            Act::Step(by) => self.step(self.active, *by, cx.settings.scrolling, cx.services),
            Act::AllSeries(forward) => self.show_next_series(*forward, cx.services),
            Act::SyncBy(by) => {
                self.sync_by(*by, cx.settings);
                cx.requests.push(ViewRequest::SaveSettings);
            }
            Act::Join => self.ask_to_join(),
            Act::Part => self.ask_for_part(),
            Act::Split(by) => self.split(*by, cx.services),
            Act::WholeSeries => self.show_whole_series(cx.services),
            Act::Matrix => self.toggle_matrix(),
            Act::MarkMany(which) => self.mark_many(*which, cx.services),
            Act::Status(status) => self.set_status(*status, cx.services),
            Act::Comments => self.edit_comments(cx.services),
            Act::Cine => self.toggle_cine(ui.ctx(), cx.settings.cine_rate),
            Act::Speed(factor) => self.change_speed(ui.ctx(), *factor, cx),
            Act::KeyImage => self.toggle_key(cx.services),
            Act::NextKey(forward) => self.step_to_key(*forward),
            Act::Preset(number) => {
                let (usual, file) = self.presets();
                if let Some(preset) = usual.iter().chain(&file).nth(*number) {
                    self.apply(Command::SetWindowValues(preset.window()));
                }
            }
            Act::Tool(tool) => self.rois.set_tool(Some(*tool)),
            Act::Magnifier => self.magnify(!self.tools.magnifier),
            Act::Mouse(tool) => {
                self.rois.set_tool(None);
                cx.settings.mouse.left = *tool;
                cx.requests.push(ViewRequest::SaveSettings);
            }
            Act::Undo(back) => self.undo(*back),
            Act::Enlarge => self.toggle_enlarged(),
            Act::Layout(rows, columns) => self.set_layout(*rows, *columns, cx.services),
            Act::OtherSeries(forward) => {
                if let Some(id) = self.series_beside(*forward) {
                    self.show_series(self.active, id, cx.services);
                }
            }
            Act::OtherPhase(forward) => self.step_phase(*forward, cx.services.loader),
            Act::PlayPhases => self.toggle_phases(ui.ctx(), cx.settings.cine_rate),
            Act::AllPhases => self.toggle_all_phases(cx.services),
            Act::TrueSize => self.ask_true_size(),
            Act::MeasureMonitor => self.measure_monitor(ui.ctx()),
            Act::PhasesOrRow => self.toggle_one_row(cx.services),
            Act::Back if self.help => self.help = false,
            Act::Back if self.enlarged.is_some() => self.toggle_enlarged(),
            Act::Back => cx.requests.push(ViewRequest::FullScreen(false)),
            Act::Switch(Switch::Shutter) => self.toggle_shutter(ui, cx.settings),
            Act::Switch(switch) => self.switch(*switch, cx),
        }
    }

    fn switch(&mut self, switch: Switch, cx: &mut ViewContext) {
        let s = &mut *cx.settings;
        match switch {
            Switch::Smooth => return self.toggle_smooth(cx),
            // It needs a place to say something.
            Switch::Shutter => return,
            Switch::Propagate => return cx.toggle_propagate(),
            Switch::FullScreen => {
                cx.requests.push(ViewRequest::FullScreen(!cx.full_screen));
                return;
            }
            Switch::Help => {
                self.help = !self.help;
                return;
            }
            Switch::Controls => {
                s.controls_hidden = !s.controls_hidden;
                return;
            }
            Switch::Overlays => s.overlays = !s.overlays,
            Switch::Annotations => s.annotations = !s.annotations,
            Switch::NextAnnotations => s.set_level(s.level().next()),
            Switch::Sync => s.sync_position = !s.sync_position,
            Switch::Reversed => s.scrolling.reversed = !s.scrolling.reversed,
            Switch::Round => s.scrolling.round = !s.scrolling.round,
            Switch::NextSeries => s.scrolling.next_series = !s.scrolling.next_series,
            Switch::AtPointer => s.scrolling.at_pointer = !s.scrolling.at_pointer,
        }
        cx.requests.push(ViewRequest::SaveSettings);
    }

    pub(super) fn help_window(&mut self, ui: &Ui, cx: &ViewContext) {
        if !self.help {
            return;
        }
        let modal = egui::Modal::new(ui.scope_id().with("shortcuts")).show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.heading("Keys and mouse");
                if theme::tool(ui, theme::Close, false, "Close list").clicked() {
                    ui.close();
                }
            });
            let line = |ui: &mut Ui, keys: &str, text: &str| {
                ui.label(RichText::new(keys).color(theme::ACCENT));
                ui.label(text);
                ui.end_row();
            };
            let height = ui.ctx().content_rect().height() - 120.0;
            let scroll = egui::ScrollArea::vertical().max_height(height);
            scroll.show(ui, |ui| {
                if ui.button("Keyboard Shortcuts\u{2026}").clicked() {
                    let tab = FeatureTab(Kind::Arrange, crate::arrange::KEYS);
                    cx.services.ask(Request::Show(tab));
                    ui.close();
                }
                for group in SHOWN {
                    let of_group = |a: &&keys::Action| a.group == group;
                    let all = keys::actions().iter().filter(of_group);
                    ui.add_space(6.0);
                    ui.strong(group);
                    egui::Grid::new(group)
                        .num_columns(2)
                        .min_col_width(130.0)
                        .show(ui, |ui| {
                            for action in all {
                                let names = keys::all_of(action.id);
                                if !names.is_empty() {
                                    line(ui, &names, action.name);
                                }
                            }
                        });
                }
                let (usual, file) = self.presets();
                for (i, preset) in usual.iter().chain(&file).take(9).enumerate() {
                    ui.label(format!("{}   {}", i + 1, preset.name));
                }
                ui.add_space(6.0);
                ui.strong("Mouse");
                egui::Grid::new("mouse")
                    .num_columns(2)
                    .min_col_width(130.0)
                    .show(ui, |ui| {
                        for (keys, text) in MOUSE {
                            line(ui, keys, text);
                        }
                    });
            });
        });
        if modal.should_close() {
            self.help = false;
        }
    }
}
