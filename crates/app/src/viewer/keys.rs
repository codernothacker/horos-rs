//! What the keys and the mouse do, and the list of it.

use super::{StudyView, ViewContext, ViewRequest};
use crate::roi::TOOLS;
use crate::theme;
use eframe::egui::{self, Key, Modifiers, RichText, Ui};
use viewer_engine::{
    Command, DisplayUnit, WindowChoice, WindowPreset, Zoom, own_windows, usual_presets,
};
use viewer_roi_tools::Tool;

#[derive(Clone, Debug)]
enum Act {
    Image(Command),
    Cine,
    /// Factor for the speed.
    Speed(f64),
    KeyImage,
    /// Forwards or not.
    NextKey(bool),
    /// From 0.
    Preset(usize),
    /// Of ROIs.
    Tool(Tool),
    Undo,
    Redo,
    Magnifier,
    Smooth,
    Overlays,
    /// The series after the one of the active tile, or the one before.
    OtherSeries(bool),
    Propagate,
    FullScreen,
    Back,
    Controls,
    Help,
}

/// One line of the list. Any of the keys does it.
struct Shortcut {
    keys: Vec<(Modifiers, Key, Act)>,
    /// Instead of the names of the keys.
    name: Option<&'static str>,
    text: &'static str,
}

/// The keys, by group. The same list is used for the help, so nothing can be missing there.
fn shortcuts() -> Vec<(&'static str, Vec<Shortcut>)> {
    let plain = |keys: &[(Key, Act)], text| Shortcut {
        keys: keys
            .iter()
            .map(|(k, a)| (Modifiers::NONE, *k, a.clone()))
            .collect(),
        name: None,
        text,
    };
    let image = |key, command, text| plain(&[(key, Act::Image(command))], text);
    let both = |a, b, by: i64, text| {
        let step = |by| Act::Image(Command::Scroll(by));
        plain(&[(a, step(-by)), (b, step(by))], text)
    };
    let digits = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
    ];
    let digits = digits.iter().enumerate();
    let presets: Vec<_> = digits.map(|(i, key)| (*key, Act::Preset(i))).collect();
    let command = |modifiers, key, act: Act| (modifiers, key, act);
    vec![
        (
            "Images",
            vec![
                // Before the same keys alone.
                Shortcut {
                    keys: vec![
                        command(Modifiers::COMMAND, Key::ArrowLeft, Act::OtherSeries(false)),
                        command(Modifiers::COMMAND, Key::ArrowRight, Act::OtherSeries(true)),
                    ],
                    name: None,
                    text: "Previous series, next series",
                },
                both(Key::ArrowUp, Key::ArrowDown, 1, "Image before, next image"),
                both(Key::ArrowLeft, Key::ArrowRight, 1, "The same"),
                both(Key::PageUp, Key::PageDown, 10, "Ten images"),
                plain(
                    &[
                        (Key::Home, Act::Image(Command::GoTo(0))),
                        (Key::End, Act::Image(Command::GoTo(usize::MAX))),
                    ],
                    "First image, last image",
                ),
                plain(&[(Key::Space, Act::Cine)], "Play or stop"),
                plain(
                    &[
                        (Key::Plus, Act::Speed(1.25)),
                        (Key::Equals, Act::Speed(1.25)),
                        (Key::Minus, Act::Speed(0.8)),
                    ],
                    "Play faster, slower",
                ),
                Shortcut {
                    keys: vec![
                        command(Modifiers::NONE, Key::K, Act::KeyImage),
                        command(Modifiers::COMMAND, Key::K, Act::KeyImage),
                    ],
                    name: None,
                    text: "Mark as key image, or not",
                },
                plain(
                    &[(Key::P, Act::NextKey(false)), (Key::N, Act::NextKey(true))],
                    "Key image before, next key image",
                ),
            ],
        ),
        (
            "View",
            vec![
                image(Key::F, Command::SetZoom(Zoom::Fit), "Fit"),
                image(Key::I, Command::ToggleInvert, "Invert"),
                image(Key::H, Command::FlipHorizontal, "Flip left to right"),
                image(Key::V, Command::FlipVertical, "Flip top to bottom"),
                image(Key::R, Command::Reset, "Reset"),
                plain(&[(Key::Z, Act::Magnifier)], "Magnifying glass"),
                plain(&[(Key::S, Act::Smooth)], "Smooth pixels"),
                plain(&[(Key::O, Act::Overlays)], "Overlays"),
                Shortcut {
                    // Redo first, because undo also takes the key with shift held.
                    keys: vec![
                        command(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z, Act::Redo),
                        command(Modifiers::COMMAND, Key::Y, Act::Redo),
                        command(Modifiers::COMMAND, Key::Z, Act::Undo),
                    ],
                    name: None,
                    text: "Redo, redo, undo; of ROIs while a tool is active",
                },
                Shortcut {
                    keys: vec![command(Modifiers::COMMAND, Key::G, Act::Propagate)],
                    name: None,
                    text: "Propagate: the view changes in the other images, too",
                },
                plain(&[(Key::F11, Act::FullScreen)], "Full screen"),
                plain(
                    &[(Key::Escape, Act::Back)],
                    "End the ROI tool; back to all tiles, or from the full screen",
                ),
                plain(&[(Key::J, Act::Controls)], "Hide or show the controls"),
                plain(&[(Key::F1, Act::Help)], "This list"),
            ],
        ),
        (
            "Window",
            vec![
                Shortcut {
                    name: Some("1 to 9"),
                    ..plain(&presets, "Windows of the menu")
                },
                image(
                    Key::Num0,
                    Command::SetWindow(WindowChoice::Default),
                    "As in the file",
                ),
            ],
        ),
        (
            "ROIs",
            TOOLS
                .iter()
                .map(|(tool, text, key)| plain(&[(*key, Act::Tool(*tool))], text))
                .collect(),
        ),
    ]
}

const MOUSE: [(&str, &str); 16] = [
    ("Wheel", "Change the image"),
    (
        "Drag",
        "The tool chosen for the left button in the toolbar, at first the window",
    ),
    (
        "Right-drag",
        "The tool chosen for the right button, at first zoom (it moved the image before)",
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
        "Draw, or move an ROI and its values",
    ),
    ("Enter, Del", "End a polygon, delete a point or an ROI"),
    (
        "Copy, paste",
        "The usual keys, for ROIs while a tool is active",
    ),
];

fn name(modifiers: Modifiers, key: Key) -> String {
    let command = if cfg!(target_os = "macos") {
        "Cmd+"
    } else {
        "Ctrl+"
    };
    let shift = if modifiers.shift { "Shift+" } else { "" };
    let command = if modifiers.command { command } else { "" };
    // The font of the system has no arrows.
    let key = match key {
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::PageUp => "Page up",
        Key::PageDown => "Page down",
        Key::Plus => "+",
        Key::Equals => "=",
        Key::Minus => "-",
        key => key.name(),
    };
    format!("{command}{shift}{key}")
}

impl StudyView {
    /// Windows that the number keys choose: usual ones for the modality, then those of the
    /// file.
    pub(super) fn presets(&self) -> (Vec<WindowPreset>, Vec<WindowPreset>) {
        let Some(content) = self.active() else {
            return Default::default();
        };
        let header = content.shown().map(|(_, f)| &f.header);
        let file = header.map(|h| h.presets.clone());
        let factor = header.and_then(|h| h.suv_factor);
        let modality = &content.row.modality;
        let mut usual = usual_presets(modality, factor);
        let gray = header.filter(|h| !h.color);
        usual.extend(gray.map_or_else(Vec::new, |h| own_windows(modality, &h.unit, factor)));
        (usual, file.unwrap_or_default())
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
        self.rois.clipboard_keys(ui);
        for shortcut in shortcuts().into_iter().flat_map(|g| g.1) {
            for (modifiers, key, act) in shortcut.keys {
                if self.help && !matches!(act, Act::Help | Act::Back) {
                    continue;
                }
                let idle = self.enlarged.is_none() && !cx.full_screen && !self.help;
                if matches!(act, Act::Back) && idle {
                    // For somebody else.
                    continue;
                }
                let times = ui.input_mut(|i| i.count_and_consume_key(modifiers, key));
                for _ in 0..times {
                    self.act(&act, ui, cx);
                }
            }
        }
    }

    fn act(&mut self, act: &Act, ui: &Ui, cx: &mut ViewContext) {
        match act {
            Act::Image(command) => self.apply(command.clone()),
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
            Act::Undo => self.undo(true),
            Act::Redo => self.undo(false),
            Act::Magnifier => self.magnify(!self.tools.magnifier),
            Act::Smooth => self.toggle_smooth(cx),
            Act::Overlays => {
                cx.settings.overlays = !cx.settings.overlays;
                cx.requests.push(ViewRequest::SaveSettings);
            }
            Act::OtherSeries(forward) => {
                if let Some(id) = self.series_beside(*forward) {
                    self.show_series(self.active, id, cx.services);
                }
            }
            Act::Propagate => cx.toggle_propagate(),
            Act::FullScreen => cx.requests.push(ViewRequest::FullScreen(!cx.full_screen)),
            Act::Back if self.help => self.help = false,
            Act::Back if self.enlarged.is_some() => self.toggle_enlarged(),
            Act::Back => cx.requests.push(ViewRequest::FullScreen(false)),
            Act::Controls => cx.settings.controls_hidden = !cx.settings.controls_hidden,
            Act::Help => self.help = !self.help,
        }
    }

    pub(super) fn help_window(&mut self, ui: &Ui) {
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
                for (group, list) in shortcuts() {
                    ui.add_space(6.0);
                    ui.strong(group);
                    egui::Grid::new(group)
                        .num_columns(2)
                        .min_col_width(130.0)
                        .show(ui, |ui| {
                            for s in list {
                                let names = s.keys.iter().map(|(m, k, _)| name(*m, *k));
                                let names: Vec<_> = names.collect();
                                line(ui, s.name.unwrap_or(&names.join("  ")), s.text);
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
