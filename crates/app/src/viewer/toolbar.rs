//! The bar above the images.

use super::cine::{MAX_RATE, clock};
use super::icons::Icon;
use super::key_images::KeyImages;
use super::{Content, LAYOUTS, StudyView, Tile, ViewContext, ViewRequest};
use crate::overflow::{self, Part};
use crate::{feature, theme};
use eframe::egui::containers::menu::{MenuButton, MenuConfig, SubMenuButton, is_in_menu};
use eframe::egui::{
    self, Align, DragValue, Layout, PopupCloseBehavior, Role, Sense, Ui, WidgetInfo, vec2,
};
use std::f64::consts::FRAC_PI_2;
use viewer_engine::{
    Cine, CineMode, Clut, Command, Direction, Grid, WindowChoice, Zoom, color_table,
    color_table_names,
};

/// Tools that stay together when the window is narrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tool {
    Layouts,
    Layout,
    Images,
    Window,
    Levels,
    Colours,
    Invert,
    FlipHorizontal,
    FlipVertical,
    Rotate,
    Fit,
    Actual,
    Reset,
    Text,
    Overlays,
    Smooth,
    Link,
    Rois,
    Cine,
    KeyImages,
    Print,
    /// Why a tile does not follow.
    Refused,
}

/// The order in which they go into the menu. The most used ones are last.
const TO_THE_MENU: [Tool; 21] = [
    Tool::Smooth,
    Tool::Actual,
    Tool::Print,
    Tool::Overlays,
    Tool::FlipVertical,
    Tool::FlipHorizontal,
    Tool::Text,
    Tool::Colours,
    Tool::Images,
    Tool::Rotate,
    Tool::KeyImages,
    Tool::Layout,
    Tool::Reset,
    Tool::Levels,
    Tool::Link,
    Tool::Fit,
    Tool::Invert,
    Tool::Cine,
    Tool::Layouts,
    Tool::Rois,
    Tool::Window,
];

impl StudyView {
    /// Why a tile does not follow, for when the images have no text.
    fn refused(&self) -> Option<&str> {
        let contents = self.tiles.iter().filter_map(Tile::content);
        contents.filter_map(|c| c.marks.refused.as_deref()).next()
    }

    pub(super) fn tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        ui.horizontal(|ui| {
            // The buttons at the right keep their place.
            let room = ui.available_width() - 4.0 * 32.0;
            let parts = self.parts(cx);
            overflow::line(ui, &parts, room, |ui, tool| self.tool(ui, cx, tool));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::tool(ui, theme::Close, false, "Close study").clicked() {
                    cx.requests.push(ViewRequest::Close);
                }
                let (icon, hint, wish) = if cx.own_window {
                    (Icon::Dock, "Back to the main window", ViewRequest::Dock)
                } else {
                    (Icon::OwnWindow, "Own window", ViewRequest::TearOff)
                };
                if theme::tool(ui, icon, false, hint).clicked() {
                    cx.requests.push(wish);
                }
                let on = cx.full_screen;
                if theme::tool(ui, Icon::FullScreen, on, "Full screen (F11)").clicked() {
                    cx.requests.push(ViewRequest::FullScreen(!on));
                }
                if theme::tool(ui, Icon::Help, self.help, "Keys and mouse (F1)").clicked() {
                    self.help = !self.help;
                }
            });
        });
    }

    /// What there is to show, in its order.
    fn parts(&self, cx: &ViewContext) -> Vec<Part<Tool>> {
        use Tool as T;
        let refused = self.refused().is_some() && !cx.settings.annotations;
        let playing = self.active().is_some_and(Content::playing);
        let groups: [&[Tool]; 7] = [
            &[T::Layouts, T::Layout, T::Images],
            &[
                T::Window,
                T::Levels,
                T::Colours,
                T::Invert,
                T::FlipHorizontal,
                T::FlipVertical,
                T::Rotate,
                T::Fit,
                T::Actual,
                T::Reset,
            ],
            &[T::Text, T::Overlays, T::Smooth, T::Link],
            &[T::Rois],
            &[T::Cine],
            &[T::KeyImages, T::Print],
            &[T::Refused],
        ];
        let part = |(group, what): (usize, Tool)| Part {
            what,
            group: group as u8,
            rank: TO_THE_MENU.iter().position(|t| *t == what).unwrap_or(0) as u8,
            active: match what {
                T::Rois => self.rois.tool().is_some() || self.rois.is_unsaved(),
                T::Cine => playing,
                T::Refused => true,
                _ => false,
            },
        };
        let all = groups.iter().enumerate();
        let all = all.flat_map(|(n, group)| group.iter().map(move |t| (n, *t)));
        all.filter(|(_, t)| *t != T::Refused || refused)
            .map(part)
            .collect()
    }

    fn tool(&mut self, ui: &mut Ui, cx: &mut ViewContext, tool: Tool) {
        let command = match tool {
            Tool::Layouts => {
                for (rows, columns) in LAYOUTS {
                    let on = self.grid == Grid::new(rows, columns);
                    let hint = format!("Layout {rows} x {columns}");
                    if theme::tool(ui, Icon::Grid(rows, columns), on, &hint).clicked() {
                        self.set_layout(rows, columns, cx.services);
                    }
                }
                return;
            }
            Tool::Layout => {
                if let Some(grid) = grid_menu(ui, "Layout", "Layout", self.grid) {
                    self.set_layout(grid.rows(), grid.columns(), cx.services);
                }
                return;
            }
            Tool::Images => {
                let images = self.active().map(Content::grid);
                ui.add_enabled_ui(images.is_some(), |ui| {
                    let grid = grid_menu(ui, "Images", "Images", images.unwrap_or_default());
                    if let Some(grid) = grid {
                        self.set_images(grid.rows(), grid.columns());
                    }
                });
                return;
            }
            Tool::Window | Tool::Levels | Tool::Colours => {
                ui.add_enabled_ui(self.active().is_some(), |ui| match tool {
                    Tool::Window => self.window_menu(ui),
                    Tool::Levels => self.window_fields(ui),
                    _ => self.color_menu(ui),
                });
                return;
            }
            Tool::Text => {
                let hint = "Text on images";
                if theme::tool(ui, Icon::Text, cx.settings.annotations, hint).clicked() {
                    cx.settings.annotations = !cx.settings.annotations;
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                return;
            }
            Tool::Overlays => {
                let hint = "Overlays (O)";
                if theme::tool(ui, Icon::Overlay, cx.settings.overlays, hint).clicked() {
                    cx.settings.overlays = !cx.settings.overlays;
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                return;
            }
            Tool::Smooth => {
                let smooth = self.active().map_or(self.smooth, Content::is_smooth);
                if theme::tool(ui, Icon::Smooth, smooth, "Smooth pixels (S)").clicked() {
                    self.toggle_smooth(cx);
                }
                return;
            }
            Tool::Link => return self.link_menu(ui, cx),
            Tool::Rois => {
                if self.rois.button(ui, &mut cx.settings.rois) {
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                if let Some(back) = self.rois.take_undo() {
                    self.undo(back);
                }
                return;
            }
            Tool::Cine => return self.cine_tools(ui, cx),
            Tool::KeyImages => return self.key_tools(ui, cx),
            Tool::Print => {
                if theme::tool(ui, Icon::Print, false, "Print or save as PDF").clicked() {
                    let shown = Some(Box::new(self.save()));
                    let command = feature::Command::Print {
                        study: self.study,
                        shown,
                    };
                    let request = feature::Request::To(feature::Kind::Print, command);
                    cx.services.ask(request);
                    ui.close();
                }
                return;
            }
            Tool::Refused => {
                if let Some(refused) = self.refused() {
                    theme::chip(ui, "Not linked", theme::WARN).on_hover_text(refused);
                }
                return;
            }
            Tool::Invert => (Icon::Invert, "Invert (I)", Command::ToggleInvert),
            Tool::FlipHorizontal => (
                Icon::FlipHorizontal,
                "Flip left to right (H)",
                Command::FlipHorizontal,
            ),
            Tool::FlipVertical => (
                Icon::FlipVertical,
                "Flip top to bottom (V)",
                Command::FlipVertical,
            ),
            Tool::Rotate => (Icon::Rotate, "Rotate clockwise", Command::Rotate(FRAC_PI_2)),
            Tool::Fit => (Icon::Fit, "Fit (F)", Command::SetZoom(Zoom::Fit)),
            Tool::Actual => (
                Icon::Actual,
                "One screen pixel per image pixel",
                Command::SetZoom(Zoom::Scale(1.0)),
            ),
            Tool::Reset => (Icon::Reset, "Reset (R)", Command::Reset),
        };
        let (icon, hint, command) = command;
        let inverted = self.active().is_some_and(|c| c.viewport.state().invert);
        ui.add_enabled_ui(self.active().is_some(), |ui| {
            if theme::tool(ui, icon, tool == Tool::Invert && inverted, hint).clicked() {
                self.apply(command);
            }
        });
    }

    fn link_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let before = cx.settings.clone();
        let open = settings_menu(ui, "Link", |ui| {
            let s = &mut *cx.settings;
            ui.checkbox(&mut s.sync_position, "Position");
            ui.checkbox(&mut s.sync_window, "Window");
            ui.checkbox(&mut s.sync_zoom, "Zoom and pan");
            ui.separator();
            ui.checkbox(&mut s.reference_lines, "Reference lines");
            ui.add_enabled_ui(s.reference_lines, |ui| {
                ui.checkbox(&mut s.reference_ends, "First and last slice");
            });
            ui.separator();
            self.compare_entries(ui, cx);
        });
        if !open {
            self.forget_earlier();
        }
        if *cx.settings != before {
            cx.requests.push(ViewRequest::SaveSettings);
        }
    }

    fn color_menu(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        ui.menu_button("Colours", |ui| {
            let now = self.active().map(|c| &c.viewport.state().clut);
            if ui
                .selectable_label(now == Some(&Clut::Gray), "Grey")
                .clicked()
            {
                chosen = Some(Clut::Gray);
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| {
                    for name in color_table_names() {
                        let (rect, _) = ui.allocate_exact_size(vec2(150.0, 20.0), Sense::hover());
                        let strip =
                            egui::Rect::from_min_size(rect.min + vec2(0.0, 4.0), vec2(48.0, 12.0));
                        if let Some(table) = color_table(name) {
                            color_strip(ui, strip, table);
                        }
                        let on = matches!(now, Some(Clut::Named(n)) if n == name);
                        let place = rect.with_min_x(strip.right() + 6.0);
                        if ui.put(place, egui::Button::selectable(on, name)).clicked() {
                            chosen = Some(Clut::Named(name.into()));
                        }
                    }
                });
            if chosen.is_some() {
                ui.close();
            }
        });
        if let Some(clut) = chosen {
            self.apply(Command::SetClut(clut));
        }
    }

    /// Level and width as numbers, to type or to drag.
    fn window_fields(&mut self, ui: &mut Ui) {
        let Some(content) = self.active_mut() else {
            return;
        };
        let Some(now) = content.viewport.windowing().map(|w| w.window) else {
            return;
        };
        let mut window = now;
        // Other digits must not move the buttons behind them, or even the images.
        let least = std::mem::replace(&mut ui.spacing_mut().interact_size.x, 64.0);
        let speed = (now.width / 200.0).max(0.001);
        let decimals = if now.width < 20.0 { 2 } else { 0 };
        for name in ["Level", "Width"] {
            let value = if name == "Level" {
                &mut window.center
            } else {
                &mut window.width
            };
            let field = DragValue::new(value)
                .speed(speed)
                .max_decimals(decimals)
                .update_while_editing(false);
            let field = ui.add(field.prefix(format!("{} ", &name[..1])));
            if field.drag_started() {
                content.viewport.begin_gesture();
            }
            let stopped = field.drag_stopped();
            field.on_hover_text(name);
            if window != now {
                content.apply(Command::SetWindowValues(window));
            }
            if stopped {
                content.viewport.end_gesture();
            }
        }
        ui.spacing_mut().interact_size.x = least;
    }

    fn window_menu(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        ui.menu_button("Window", |ui| {
            for (name, choice) in [
                ("As in the file", WindowChoice::Default),
                ("Full range of each image", WindowChoice::AutoRange),
            ] {
                if ui.button(name).clicked() {
                    chosen = Some(Command::SetWindow(choice));
                }
            }
            let (usual, file) = self.presets();
            let mut number = 0;
            for list in [usual, file] {
                if list.is_empty() {
                    continue;
                }
                ui.separator();
                for p in list {
                    let text = format!("{}   {} / {}", p.name, p.center, p.width);
                    number += 1;
                    let key = match number {
                        1..=9 => number.to_string(),
                        _ => String::new(),
                    };
                    if ui.add(egui::Button::new(text).shortcut_text(key)).clicked() {
                        chosen = Some(Command::SetWindowValues(p.window()));
                    }
                }
            }
        });
        if let Some(command) = chosen {
            self.apply(command);
            ui.close();
        }
    }
}

impl StudyView {
    fn key_tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        ui.add_enabled_ui(self.active().is_some(), |ui| {
            let on = self.active().is_some_and(Content::is_key);
            if theme::tool(ui, Icon::KeyImage, on, "Key image (K)").clicked() {
                self.toggle_key(cx.services);
            }
            settings_menu(ui, "Key images", |ui| {
                let images = self.active().map(|c| &c.key_images);
                let any = images.is_some_and(KeyImages::any);
                let mut only = images.is_some_and(KeyImages::only);
                ui.add_enabled_ui(any || only, |ui| {
                    if ui.button("Next (N)").clicked() {
                        self.step_to_key(true);
                    }
                    if ui.button("Previous (P)").clicked() {
                        self.step_to_key(false);
                    }
                    if ui.checkbox(&mut only, "Key images only").changed() {
                        self.show_only_keys(only, cx.services);
                    }
                });
            });
        });
    }

    fn cine_tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let several = self.active().is_some_and(|c| c.viewport.frame_count() > 1);
        ui.add_enabled_ui(several, |ui| {
            let on = self.active().is_some_and(Content::playing);
            let (icon, hint) = if on {
                (Icon::Stop, "Stop (space bar)")
            } else {
                (Icon::Play, "Play (space bar)")
            };
            if theme::tool(ui, icon, on, hint).clicked() {
                self.toggle_cine(ui.ctx(), cx.settings.cine_rate);
            }
            settings_menu(ui, "Cine", |ui| self.cine_menu(ui, cx));
        });
        let content = self.active().filter(|c| c.playing());
        if let Some(player) = content.and_then(|c| c.player.as_ref())
            && !cx.settings.annotations
        {
            theme::chip(ui, &player.speed(), theme::TEXT);
        }
    }

    fn cine_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let now = clock(ui.ctx());
        let usual = cx.settings.cine_rate;
        let Some(content) = self.active_mut() else {
            return;
        };
        let frame = content.viewport.state().frame;
        let cine = &mut content.player(usual).cine;
        let mut rate = cine.rate();
        let speed = DragValue::new(&mut rate)
            .range(Cine::MIN_RATE..=MAX_RATE)
            .speed(0.2)
            .max_decimals(1)
            .update_while_editing(false)
            .suffix(" images/s");
        if ui.add(speed).on_hover_text("Speed (+ and -)").changed() {
            content.set_speed(rate, now, cx);
        }
        let cine = &mut content.player(usual).cine;
        ui.separator();
        for (name, direction) in [
            ("Forward", Direction::Forward),
            ("Backward", Direction::Reverse),
        ] {
            if ui.radio(cine.direction() == direction, name).clicked() {
                cine.set_direction(direction, now);
            }
        }
        ui.separator();
        for (name, mode) in [
            ("Again from the start", CineMode::Loop),
            ("Back and forth", CineMode::Bounce),
            ("Once", CineMode::Once),
        ] {
            if ui.radio(cine.mode() == mode, name).clicked() {
                cine.set_mode(mode, now);
            }
        }
        ui.separator();
        let range = cine.range();
        let count = content.viewport.frame_count();
        let cine = &mut content.player(usual).cine;
        let (mut first, mut last) = (range.start() + 1, range.end() + 1);
        ui.horizontal(|ui| {
            fn end(v: &mut usize) -> DragValue<'_> {
                DragValue::new(v).speed(0.1).update_while_editing(false)
            }
            ui.label("Images");
            let a = ui.add(end(&mut first).range(1..=last)).changed();
            ui.label("to");
            let b = ui.add(end(&mut last).range(first..=count)).changed();
            if a || b {
                cine.set_range(first - 1..=last - 1, now);
            }
        });
        for (name, range) in [
            ("Begin with this image", frame..=(*range.end()).max(frame)),
            ("End with this image", (*range.start()).min(frame)..=frame),
            ("All images", 0..=count - 1),
        ] {
            if ui.button(name).clicked() {
                cine.set_range(range, now);
            }
        }
    }
}

/// A menu that stays open while several things are set. Says whether it is open.
pub(super) fn settings_menu(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) -> bool {
    let config = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    let menu = if is_in_menu(ui) {
        SubMenuButton::new(title).config(config).ui(ui, content).1
    } else {
        MenuButton::new(title).config(config).ui(ui, content).1
    };
    menu.is_some()
}

fn color_strip(ui: &Ui, rect: egui::Rect, table: &[[u8; 4]; 256]) {
    let mut mesh = egui::Mesh::default();
    const PARTS: usize = 32;
    for i in 0..PARTS {
        let [r, g, b, _] = table[i * 255 / (PARTS - 1)];
        let x = |i: usize| rect.left() + rect.width() * i as f32 / PARTS as f32;
        let part = egui::Rect::from_x_y_ranges(x(i)..=x(i + 1), rect.y_range());
        mesh.add_colored_rect(part, egui::Color32::from_rgb(r, g, b));
    }
    ui.painter().add(mesh);
}

/// Rows and columns are chosen by pointing at the last cell.
fn grid_menu(ui: &mut Ui, title: &str, what: &str, now: Grid) -> Option<Grid> {
    const MOST: u32 = 4;
    let mut chosen = None;
    ui.menu_button(title, |ui| {
        let (step, size) = (26.0, vec2(24.0, 20.0));
        let area = vec2(step * MOST as f32, 22.0 * MOST as f32);
        let (all, _) = ui.allocate_exact_size(area, Sense::hover());
        let at = |row: u32, column: u32| {
            let corner = all.min + vec2(step * column as f32, 22.0 * row as f32);
            egui::Rect::from_min_size(corner, size)
        };
        let cells = (0..MOST).flat_map(|r| (0..MOST).map(move |c| (r, c)));
        let mut pointed = None;
        for (row, column) in cells.clone() {
            let grid = Grid::new(row + 1, column + 1);
            let id = ui.scope_id().with(("cell", row, column));
            let response = ui.interact(at(row, column), id, Sense::click());
            let text = format!("{what} grid {} x {}", row + 1, column + 1);
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, grid == now, &text));
            if response.hovered() || response.has_focus() {
                pointed = Some(grid);
            }
            if response.clicked() {
                chosen = Some(grid);
            }
        }
        let shown = pointed.unwrap_or(now);
        for (row, column) in cells {
            let on = row < shown.rows() && column < shown.columns();
            let fill = if on { theme::SELECTED } else { theme::RAISED };
            ui.painter()
                .rect_filled(at(row, column), theme::RADIUS, fill);
        }
        ui.label(format!("{} x {}", shown.rows(), shown.columns()));
        if chosen.is_some() {
            ui.close();
        }
    });
    chosen
}
