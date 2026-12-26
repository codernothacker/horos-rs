//! The tools: those in the dock below the images, and all of them in its menu, first what
//! Horos has, in its order, then our own.

use super::cine::{MAX_RATE, clock};
use super::controls::Panel;
use super::fusion::Over;
use super::icons::Icon;
use super::key_images::KeyImages;
use super::link::{in_short, most_important};
use super::mouse::MouseTool;
use super::own::own_names;
use super::settings::Annotations;
use super::slab::{Slab, USUAL};
use super::true_size::PIXEL_BY_PIXEL;
use super::{Content, LAYOUTS, Settings, StudyView, Tile, ViewContext, ViewRequest, is_shown};
use crate::browser::series_title;
use crate::keys;
use crate::look::{Glyph, Size, search, widgets};
use crate::mpr::bar::{cluts, numbers, opacity_kind};
use crate::mpr::look::{Look, full_range, presets, unit_of};
use crate::roi::{TOOLS, usual_key};
use crate::toolbar::{self as bar, Entry, Item, Place};
use crate::{feature, theme};
use eframe::egui::containers::menu::{MenuButton, MenuConfig, SubMenuButton, is_in_menu};
use eframe::egui::{
    self, Button, DragValue, PopupCloseBehavior, RichText, Role, Sense, Slider, Ui, WidgetInfo,
    vec2,
};
use std::f64::consts::FRAC_PI_2;
use std::sync::Arc;
use viewer_engine::{
    Cine, CineMode, Clut, Command, Direction, Grid, SlabKind, WindowChoice, Zoom, color_table,
    color_table_names,
};
use viewer_library::{SeriesId, SeriesRow};
use viewer_mpr::{SeriesVolume, View};
use viewer_roi_tools::Tool as Roi;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Tool {
    Database,
    Windows,
    Series,
    Annotations,
    Patient,
    Mouse,
    Window,
    Volume,
    Orientation,
    Fusion,
    ThickSlab,
    /// Filters, subtraction, colours, order and panels.
    Change,
    Sync,
    Propagate,
    Browse,
    Rate,
    Phases,
    MetaData,
    MovieExport,
    // What Horos has in its menus or not at all.
    Link,
    KeyImages,
    Reset,
    Fit,
    Actual,
    FlipHorizontal,
    FlipVertical,
    Rotate,
    Invert,
    Overlays,
    Shutter,
    Smooth,
    Print,
    /// Of the window.
    Close,
}

const SHUTTER: &str =
    "Shutter: covers what is outside of the selected ROI, or of the shutter of the file";

/// The name of the dock, for the sheet that chooses its tools.
pub const DOCK: &str = "dock";

/// A place in the dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum InDock {
    Mouse(MouseTool),
    Roi(Roi),
    /// Whichever ROI tool is used.
    Rois,
    Slab,
    Fusion,
    Cine,
    Phases,
    Filter,
    Subtract,
    Navigator,
    Magnifier,
    Key,
    Volume,
    Do(Tool),
}

const DOCKED: [Item<InDock>; 30] = {
    const fn docked(what: InDock, key: &'static str, name: &'static str, rank: u8) -> Item<InDock> {
        // Those without a rank are only offered.
        let place = if rank > 0 {
            Place::Usual
        } else {
            Place::Offered
        };
        Item {
            what,
            key,
            name,
            place,
            rank,
            active: false,
        }
    }
    use InDock as D;
    [
        docked(D::Mouse(MouseTool::Window), "contrast", "Contrast", 20),
        docked(D::Mouse(MouseTool::Move), "move", "Move", 19),
        docked(D::Mouse(MouseTool::Zoom), "zoom", "Zoom", 18),
        docked(D::Mouse(MouseTool::Scroll), "scroll", "Scroll", 12),
        docked(D::Mouse(MouseTool::Rotate), "rotate", "Rotate", 0),
        docked(D::Roi(Roi::Length), "length", "Length", 17),
        docked(D::Roi(Roi::Oval), "oval", "Oval", 15),
        docked(D::Roi(Roi::Angle), "angle", "Angle", 11),
        docked(D::Roi(Roi::Arrow), "arrow", "Arrow", 9),
        docked(D::Rois, "rois", "All ROI Tools", 14),
        docked(D::Slab, "slab", "Thick Slab", 8),
        docked(D::Fusion, "fusion", "Fusion", 7),
        docked(D::Cine, "cine", "Cine", 13),
        docked(D::Phases, "phases", "4D Player", 14),
        docked(D::Volume, "volume", "2D/3D", 16),
        docked(D::Key, "key", "Key Image", 10),
        docked(D::Filter, "filter", "Convolution Filters", 0),
        docked(D::Subtract, "subtraction", "Subtraction", 0),
        docked(D::Magnifier, "magnifier", "Magnifying Glass", 0),
        docked(D::Navigator, "navigator", "Navigator Panel", 0),
        docked(D::Do(Tool::Reset), "reset", "Reset", 0),
        docked(D::Do(Tool::Fit), "fit", "Scale to Fit", 0),
        docked(D::Do(Tool::Actual), "actual", PIXEL_BY_PIXEL, 0),
        docked(D::Do(Tool::Invert), "invert", "Invert", 0),
        docked(
            D::Do(Tool::FlipHorizontal),
            "flip-horizontal",
            "Flip Horizontal",
            0,
        ),
        docked(
            D::Do(Tool::FlipVertical),
            "flip-vertical",
            "Flip Vertical",
            0,
        ),
        docked(D::Do(Tool::Overlays), "overlays", "Overlays", 0),
        docked(D::Do(Tool::Shutter), "shutter", "Shutter", 0),
        docked(D::Do(Tool::Smooth), "smooth", "Smooth", 0),
        docked(D::Do(Tool::Print), "print", "Print", 0),
    ]
};

/// The rank says what goes into the menu first when the window is narrow.
const fn item(what: Tool, key: &'static str, name: &'static str, rank: u8) -> Entry<Tool> {
    Entry::Item(Item {
        what,
        key,
        name,
        place: Place::Usual,
        rank,
        active: false,
    })
}

const ENTRIES: [Entry<Tool>; 34] = {
    use Tool as T;
    [
        item(T::Database, "database", "Database", 24),
        item(T::Windows, "windows", "Windows", 23),
        item(T::Series, "series", "Series", 18),
        item(T::Annotations, "annotations", "Annotations", 19),
        item(T::Patient, "patient", "Patient", 15),
        item(T::Mouse, "mouse", "Mouse button function", 26),
        item(T::Window, "window", "WL/WW & CLUT", 25),
        item(T::Volume, "volume", "2D/3D", 22),
        item(T::Orientation, "orientation", "Orientation", 12),
        item(T::Fusion, "fusion", "Fusion", 11),
        item(T::ThickSlab, "thick-slab", "Thick Slab", 10),
        item(T::Change, "change", "Filters & Series", 10),
        Entry::Space,
        item(T::MovieExport, "movie-export", "Movie Export", 12),
        item(T::Sync, "sync", "Sync", 20),
        item(T::Propagate, "propagate", "Propagate", 17),
        item(T::Browse, "browse", "Browse", 21),
        item(T::Rate, "rate", "Rate", 16),
        item(T::Phases, "4d-player", "4D Player", 16),
        item(T::MetaData, "meta-data", "Meta-Data", 11),
        item(T::Link, "link", "Link", 13),
        item(T::KeyImages, "key-images", "Key Images", 12),
        item(T::Reset, "reset", "Reset", 14),
        item(T::Fit, "fit", "Scale to Fit", 11),
        item(T::Actual, "actual", PIXEL_BY_PIXEL, 5),
        item(T::FlipHorizontal, "flip-horizontal", "Flip Horizontal", 8),
        item(T::FlipVertical, "flip-vertical", "Flip Vertical", 7),
        item(T::Rotate, "rotate", "Rotate 90", 6),
        item(T::Invert, "invert", "Invert", 10),
        item(T::Overlays, "overlays", "Overlays", 4),
        item(T::Shutter, "shutter", "Shutter", 4),
        item(T::Smooth, "smooth", "Smooth", 3),
        item(T::Print, "print", "Print", 9),
        Entry::Item(Item {
            what: T::Close,
            key: "window-buttons",
            name: "",
            place: Place::Always,
            rank: 0,
            active: true,
        }),
    ]
};

fn roi_glyph(tool: Roi) -> (Glyph, &'static str) {
    match tool {
        Roi::Select => (Glyph::Pointer, "Select"),
        Roi::Length => (Glyph::Length, "Length"),
        Roi::Arrow => (Glyph::Arrow, "Arrow"),
        Roi::Angle => (Glyph::Angle, "Angle"),
        Roi::Cobb => (Glyph::Angle, "Cobb angle"),
        Roi::Axis => (Glyph::Axis, "Bone axis"),
        Roi::Perpendicular => (Glyph::Perpendicular, "Perpendicular distance"),
        Roi::Rect => (Glyph::Box, "Rectangle"),
        Roi::Oval => (Glyph::Oval, "Oval"),
        Roi::ClosedPolygon => (Glyph::Polygon, "Closed polygon"),
        Roi::OpenPolygon => (Glyph::Polygon, "Open polygon"),
        Roi::Pencil => (Glyph::Pencil, "Pencil"),
        Roi::Point => (Glyph::Point, "Point"),
        Roi::Text => (Glyph::Text, "Text"),
        Roi::Brush => (Glyph::Brush, "Brush"),
        Roi::Eraser => (Glyph::Close, "Eraser"),
        Roi::Repulsor => (Glyph::Push, "Repulsor"),
    }
}

/// Several series can have the same description, so here the number belongs to it.
fn in_list(row: &SeriesRow) -> String {
    format!("{} {}", row.modality, series_title(row))
}

/// Window and colours of the series on top. Says whether the opacity table is to be edited.
fn look_on_top(ui: &mut Ui, volume: &SeriesVolume, over: &mut Over) -> bool {
    let unit = unit_of(volume);
    let Some(look) = &mut over.look else {
        return false;
    };
    numbers(ui, look, &unit, 42.0);
    let hint = "Instead of the window of the images below";
    ui.checkbox(&mut over.own_window, "Dragging changes this window")
        .on_hover_text(hint);
    ui.checkbox(&mut look.invert, "Inverted");
    ui.separator();
    opacity_kind(ui, look, &mut over.opacity);
    let edit = ui.button("Opacity Table Editor\u{2026}").clicked();
    ui.separator();
    if let Some(clut) = cluts(ui, |clut| clut == look.clut) {
        look.clut = clut;
    }
    ui.separator();
    if ui.button("Window as at the start").clicked() {
        let new = Look::of(volume);
        (look.window, look.voi) = (new.window, new.voi);
    }
    if ui.button("Full range").clicked() {
        look.window = full_range(volume);
    }
    for p in presets(volume).into_iter().flatten() {
        if ui.button(unit.preset(&p)).clicked() {
            look.window = p.window();
        }
    }
    edit
}

/// The planes of the patient.
pub(super) const VIEWS: [(View, &str); 3] = [
    (View::Axial, "Axial"),
    (View::Coronal, "Coronal"),
    (View::Sagittal, "Sagittal"),
];
/// No slab, or no series on top.
const OFF: &str = "Off";

/// How many images a slab has that is switched on, as long as nobody has said it.
fn slab_id() -> egui::Id {
    egui::Id::unique("images of a slab that is off")
}

/// As it is called in the bar.
fn long_name(kind: SlabKind) -> &'static str {
    match kind {
        SlabKind::Mean => "Mean",
        SlabKind::Max => "MIP - Maximum",
        SlabKind::Min => "MinIP - Minimum",
    }
}

/// The windows at the top of their menu, as they are called there and in the bar.
const AS_IN_FILE: &str = "Default WL & WW";
pub(super) const FULL_RANGE: &str = "Full dynamic";

impl StudyView {
    /// Why a tile does not follow, or how, for when the images have no text.
    fn refused(&self) -> Option<&str> {
        let contents = self.tiles.iter().filter_map(Tile::content);
        most_important(contents.filter_map(|c| c.marks.refused.as_deref()))
    }

    pub(super) fn is_noted(&self, settings: &Settings) -> bool {
        self.rois.tool().is_none() && self.rois.is_unsaved()
            || self.refused().is_some() && !settings.annotations
    }

    /// Why a tile does not follow, and ROIs that are not saved.
    pub(super) fn warnings(&mut self, ui: &mut Ui, cx: &ViewContext) {
        if let Some(refused) = self.refused().filter(|_| !cx.settings.annotations) {
            theme::chip(ui, in_short(refused), theme::WARN).on_hover_text(refused);
        }
        self.rois.unsaved_mark(ui);
    }

    /// All tools below each other, for the menu of the dock.
    pub(super) fn all_tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        for entry in ENTRIES {
            match entry {
                Entry::Item(item) => {
                    ui.push_id(item.what, |ui| self.tool(ui, cx, item.what));
                    ui.separator();
                }
                Entry::Space => {}
            }
        }
        let (study, view) = (Some(self.study), Some(self.id));
        search::sub(ui, "Plugins", |ui| {
            crate::plugins::entries(ui, cx.services, &cx.plugins, study, view);
        });
        let text = "Place in the body, when a volume is loaded";
        if ui.checkbox(&mut cx.settings.scout, text).changed() {
            cx.requests.push(ViewRequest::SaveSettings);
        }
        if ui.button(keys::told("Hide controls (J)")).clicked() {
            cx.settings.controls_hidden = true;
            ui.close();
        }
        if ui.button("Choose what is in the dock\u{2026}").clicked() {
            bar::open_sheet(ui.ctx(), DOCK);
            ui.close();
        }
        if ui.button("Menu bar (Alt)").clicked() {
            cx.requests.push(ViewRequest::MenuBar);
            ui.close();
        }
    }

    /// With the one that is used marked, so that it is always there.
    pub(super) fn dock_entries(&self, panel: Panel) -> Vec<Entry<InDock>> {
        let entry = |item: Item<InDock>| {
            let active = match (item.what, panel) {
                (InDock::Mouse(a), Panel::Mouse(b)) => a == b,
                (InDock::Roi(tool), Panel::Rois) => self.rois.tool() == Some(tool),
                (InDock::Rois, Panel::Rois) => !self.has_own_place(),
                (InDock::Slab, Panel::Slab)
                | (InDock::Fusion, Panel::Fusion)
                | (InDock::Cine, Panel::Cine)
                | (InDock::Phases, Panel::Phases)
                | (InDock::Filter, Panel::Filter)
                | (InDock::Subtract, Panel::Subtract) => true,
                _ => false,
            };
            Entry::Item(Item { active, ..item })
        };
        DOCKED.into_iter().map(entry).collect()
    }

    /// The ROI tool that is used is one of those beside the button for all.
    fn has_own_place(&self) -> bool {
        let own = [Roi::Length, Roi::Oval, Roi::Angle, Roi::Arrow];
        self.rois.tool().is_some_and(|t| own.contains(&t))
    }

    pub(super) fn dock_item(
        &mut self,
        ui: &mut Ui,
        size: Size,
        item: Item<InDock>,
        cx: &mut ViewContext,
    ) {
        let on = item.active;
        let joined = self.active().and_then(Content::less).unwrap_or_default();
        let joined = joined.mode.title();
        let of_joined =
            format!("{joined}: tools for a subtraction, and for two series in one image");
        let mut show = |glyph, name: &str, hint: &str| {
            widgets::dock_tool(ui, size, glyph, on, name, hint, "").clicked()
        };
        match item.what {
            InDock::Mouse(tool) => {
                let (glyph, name) = match tool {
                    MouseTool::Window => (Glyph::Contrast, "Contrast"),
                    MouseTool::Move => (Glyph::Move, "Move"),
                    MouseTool::Zoom => (Glyph::Zoom, "Zoom"),
                    MouseTool::Scroll => (Glyph::Scroll, "Scroll"),
                    MouseTool::Rotate => (Glyph::Turn, "Rotate"),
                };
                if show(glyph, name, tool.hint()) {
                    self.rois.set_tool(None);
                    self.extra = None;
                    cx.settings.mouse.left = tool;
                    cx.requests.push(ViewRequest::SaveSettings);
                }
            }
            InDock::Roi(tool) => {
                let (glyph, name) = roi_glyph(tool);
                let key = TOOLS.iter().find(|t| t.0 == tool);
                let key = key.map_or(String::new(), |t| format!(" ({})", usual_key(t.2)));
                if show(glyph, name, &format!("{name}{key}")) {
                    self.rois.set_tool((!on).then_some(tool));
                }
            }
            InDock::Rois => {
                let other = self.rois.tool().filter(|_| on);
                let (glyph, name) = other.map_or((Glyph::Pencil, "Draw"), roi_glyph);
                if show(glyph, name, "Measure and draw ROIs (M)") {
                    let used = self.rois.tool().is_some() && on;
                    self.rois.set_tool((!used).then_some(Roi::Select));
                }
            }
            InDock::Cine if !on && self.active().is_some_and(Content::playing) => {
                let hint = "Stop (space bar)";
                if widgets::plain(ui, size.control(), Glyph::Stop, true, hint, "").clicked() {
                    self.toggle_cine(ui.ctx(), cx.settings.cine_rate);
                }
            }
            InDock::Magnifier => {
                let on = self.tools.magnifier;
                let (side, hint) = (size.control(), "Magnifying glass (Z)");
                if widgets::plain(ui, side, Glyph::Find, on, hint, "").clicked() {
                    self.magnify(!on);
                }
            }
            InDock::Navigator => {
                let on = self.tools.navigator_on;
                let (side, hint) = (size.control(), "Navigator Panel");
                if widgets::plain(ui, side, Glyph::Film, on, hint, "").clicked() {
                    self.tools.navigator_on = !on;
                }
            }
            InDock::Slab
            | InDock::Fusion
            | InDock::Cine
            | InDock::Phases
            | InDock::Filter
            | InDock::Subtract => {
                let (panel, glyph, name, hint) = match item.what {
                    InDock::Slab => (Panel::Slab, Glyph::Slab, "Thick slab", "Tools for a slab"),
                    InDock::Fusion => {
                        (Panel::Fusion, Glyph::Layers, "Fusion", "Tools for a fusion")
                    }
                    InDock::Filter => (Panel::Filter, Glyph::Brush, "Filter", "Tools for filters"),
                    InDock::Subtract => (Panel::Subtract, Glyph::Contrast, joined, &*of_joined),
                    InDock::Phases => {
                        let hint = "4D Player: the phases of this series";
                        (Panel::Phases, Glyph::Clock, "Phases", hint)
                    }
                    _ => (Panel::Cine, Glyph::Film, "Cine", "Tools for a cine loop"),
                };
                if show(glyph, name, hint) {
                    self.rois.set_tool(None);
                    self.extra = (!on).then_some(panel);
                }
            }
            InDock::Key => {
                let on = self.active().is_some_and(Content::is_key);
                let hint = "Key image (K)";
                ui.add_enabled_ui(self.active().is_some(), |ui| {
                    let side = size.control();
                    if widgets::plain(ui, side, Glyph::Mark, on, hint, "").clicked() {
                        self.toggle_key(cx.services);
                    }
                });
            }
            InDock::Volume => {
                let name = "2D/3D";
                let button = widgets::plain(ui, size.control(), Glyph::Cube, false, name, "");
                egui::Popup::menu(&button).show(|ui| self.volume_entries(ui, cx));
            }
            InDock::Do(tool) => self.single(ui, size, tool, cx),
        }
    }

    /// A tool that does one thing at once.
    fn single(&mut self, ui: &mut Ui, size: Size, tool: Tool, cx: &mut ViewContext) {
        let state = self.active().map(|c| c.viewport.state());
        let (glyph, hint, on) = match tool {
            Tool::Fit => (Glyph::Fit, "Fit (F)", false),
            Tool::Actual => (Glyph::Box, PIXEL_BY_PIXEL, false),
            Tool::Invert => {
                let on = state.is_some_and(|s| s.invert);
                (Glyph::Contrast, "Invert (I)", on)
            }
            Tool::FlipHorizontal => (Glyph::Sort, "Flip left to right (H)", false),
            Tool::FlipVertical => (Glyph::Sort, "Flip top to bottom (V)", false),
            Tool::Overlays => (Glyph::Text, "Overlays (O)", cx.settings.overlays),
            Tool::Shutter => (Glyph::Box, SHUTTER, self.is_shutter_on(cx.settings)),
            Tool::Smooth => {
                let on = self.active().map_or(self.smooth, Content::is_smooth);
                (Glyph::Brush, "Smooth pixels (S)", on)
            }
            Tool::Print => (Glyph::Print, "Print or save as PDF", false),
            _ => (Glyph::Reset, "Reset (R)", false),
        };
        if !widgets::plain(ui, size.control(), glyph, on, hint, "").clicked() {
            return;
        }
        match tool {
            Tool::Fit => self.apply(Command::SetZoom(Zoom::Fit)),
            Tool::Actual => self.apply(Command::SetZoom(Zoom::Scale(1.0))),
            Tool::Invert => self.apply(Command::ToggleInvert),
            Tool::FlipHorizontal => self.apply(Command::FlipHorizontal),
            Tool::FlipVertical => self.apply(Command::FlipVertical),
            Tool::Overlays => {
                cx.settings.overlays = !on;
                cx.requests.push(ViewRequest::SaveSettings);
            }
            Tool::Shutter => self.toggle_shutter(ui, cx.settings),
            Tool::Smooth => self.toggle_smooth(cx),
            Tool::Print => self.print(cx),
            _ => self.apply(Command::Reset),
        }
    }

    pub(super) fn slab_group(&mut self, ui: &mut Ui) {
        let several = self.active().is_some_and(|c| c.viewport.frame_count() > 1);
        ui.add_enabled_ui(several, |ui| self.slab_tools(ui));
    }

    pub(super) fn fusion_group(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        self.fusion_tools(ui, cx);
    }

    fn tool(&mut self, ui: &mut Ui, cx: &mut ViewContext, tool: Tool) {
        let command = match tool {
            Tool::Database => {
                let hint = "Database: the list of studies";
                if bar::button(ui, "Database", Icon::Database, false, hint).clicked() {
                    cx.requests.push(ViewRequest::Database);
                }
                return;
            }
            Tool::Windows => return self.layout_menu(ui, cx),
            Tool::Series => return self.series_menu(ui, cx),
            Tool::Annotations => {
                annotations(ui, cx);
                if ui.button("Texts and Places\u{2026}").clicked() {
                    self.edit_texts();
                    ui.close();
                }
                return;
            }
            Tool::Patient => {
                let wish = bar::group(ui, "Patient", |ui| {
                    let patients = [
                        (false, Icon::Patient(false), false, "Previous Patient"),
                        (true, Icon::Patient(true), false, "Next Patient"),
                    ];
                    bar::segments(ui, patients)
                });
                cx.requests.extend(wish.map(ViewRequest::OtherPatient));
                return;
            }
            Tool::Mouse => return bar::group(ui, "Mouse button function", |ui| self.mouse(ui, cx)),
            Tool::Window => {
                let enabled = self.active().is_some();
                return bar::group(ui, "WL/WW & CLUT", |ui| {
                    ui.add_enabled_ui(enabled, |ui| self.window_tools(ui));
                });
            }
            Tool::Volume => return self.volume_menu(ui, cx),
            Tool::Orientation => {
                let several = self.active().is_some_and(|c| c.row.frame_count > 1);
                return bar::group(ui, "Orientation", |ui| {
                    ui.add_enabled_ui(several, |ui| self.orientation(ui, cx));
                });
            }
            Tool::Fusion => {
                let several = self.active().is_some();
                return bar::group(ui, "Fusion", |ui| {
                    ui.add_enabled_ui(several, |ui| self.fusion_tools(ui, cx));
                });
            }
            Tool::ThickSlab => {
                let several = self.active().is_some_and(Content::can_be_thick);
                return bar::group(ui, "Thick Slab", |ui| {
                    ui.add_enabled_ui(several, |ui| self.slab_tools(ui));
                });
            }
            Tool::Change => {
                let hint = "Filters, subtraction, colours and the order of the images";
                bar::menu(ui, "Filters & Series", Icon::Smooth, hint, false, |ui| {
                    self.change_entries(ui, cx);
                });
                return;
            }
            Tool::Sync => {
                let hint = "Sync: the other images of the study show the same position";
                let on = cx.settings.sync_position;
                if bar::switch(ui, "Sync", Icon::Sync, on, hint).clicked() {
                    cx.settings.sync_position = !on;
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                return;
            }
            Tool::Propagate => {
                let hint = "Propagate: window, zoom and position in the view also change in the \
                            other images of the study";
                let on = cx.settings.propagates();
                if bar::switch(ui, "Propagate", Icon::Propagate, on, hint).clicked() {
                    cx.toggle_propagate();
                }
                return;
            }
            Tool::Browse => return self.browse(ui, cx),
            Tool::Phases => return self.phase_tools(ui, cx),
            Tool::Rate => {
                let ready = |c: &Content| c.viewport.frame_count() > 1 && c.speed_known();
                let several = self.active().is_some_and(ready);
                return bar::group(ui, "Rate", |ui| {
                    ui.add_enabled_ui(several, |ui| self.rate(ui, cx));
                });
            }
            Tool::MovieExport => {
                let several = self.active().is_some_and(|c| c.viewport.frame_count() > 1);
                ui.add_enabled_ui(several, |ui| {
                    let hint = "Movie Export: this series as MP4 or PNG images";
                    if bar::button(ui, "Movie Export", Icon::Movie, false, hint).clicked() {
                        self.ask_movie(cx);
                        ui.close();
                    }
                });
                return;
            }
            Tool::MetaData => {
                let hint = "Meta-Data: all DICOM elements of this image";
                ui.add_enabled_ui(self.meta_data().is_some(), |ui| {
                    let icon = crate::metadata::Icon::Tree;
                    if bar::button(ui, "Meta-Data", icon, false, hint).clicked() {
                        self.ask_meta_data(cx);
                        ui.close();
                    }
                });
                return;
            }
            Tool::Overlays => {
                let (hint, on) = ("Overlays (O)", cx.settings.overlays);
                if bar::switch(ui, "Overlays", Icon::Overlay, on, hint).clicked() {
                    cx.settings.overlays = !on;
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                return;
            }
            Tool::Shutter => {
                let on = self.is_shutter_on(cx.settings);
                if bar::switch(ui, "Shutter", Icon::Shutter, on, SHUTTER).clicked() {
                    self.toggle_shutter(ui, cx.settings);
                }
                return;
            }
            Tool::Smooth => {
                let smooth = self.active().map_or(self.smooth, Content::is_smooth);
                let hint = "Smooth pixels (S)";
                if bar::switch(ui, "Smooth", Icon::Smooth, smooth, hint).clicked() {
                    self.toggle_smooth(cx);
                }
                return;
            }
            Tool::Link => return self.link_menu(ui, cx),
            Tool::KeyImages => {
                let enabled = self.active().is_some();
                return bar::group(ui, "Key Images", |ui| {
                    ui.add_enabled_ui(enabled, |ui| self.key_tools(ui, cx));
                });
            }
            Tool::Print => {
                let hint = "Print or save as PDF";
                if bar::button(ui, "Print", Icon::Print, false, hint).clicked() {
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
            Tool::Close => return bar::group(ui, "", |ui| self.window_buttons(ui, cx)),
            Tool::Invert => ("Invert", Icon::Invert, "Invert (I)", Command::ToggleInvert),
            Tool::FlipHorizontal => (
                "Flip Horizontal",
                Icon::FlipHorizontal,
                "Flip left to right (H)",
                Command::FlipHorizontal,
            ),
            Tool::FlipVertical => (
                "Flip Vertical",
                Icon::FlipVertical,
                "Flip top to bottom (V)",
                Command::FlipVertical,
            ),
            Tool::Rotate => (
                "Rotate 90",
                Icon::Rotate,
                "Rotate clockwise",
                Command::Rotate(FRAC_PI_2),
            ),
            Tool::Fit => (
                "Scale to Fit",
                Icon::Fit,
                "Fit (F)",
                Command::SetZoom(Zoom::Fit),
            ),
            Tool::Actual => (
                "100 %",
                Icon::Actual,
                PIXEL_BY_PIXEL,
                Command::SetZoom(Zoom::Scale(1.0)),
            ),
            Tool::Reset => ("Reset", Icon::Reset, "Reset (R)", Command::Reset),
        };
        let (name, icon, hint, command) = command;
        let inverted = self.active().is_some_and(|c| c.viewport.state().invert);
        ui.add_enabled_ui(self.active().is_some(), |ui| {
            let on = tool == Tool::Invert && inverted;
            let clicked = if tool == Tool::Invert {
                bar::switch(ui, name, icon, on, hint).clicked()
            } else {
                bar::button(ui, name, icon, on, hint).clicked()
            };
            if clicked {
                self.apply(command);
            }
        });
    }

    fn window_buttons(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        ui.spacing_mut().item_spacing.x = 2.0;
        if theme::tool(ui, Icon::Help, self.help, "Keys and mouse (F1)").clicked() {
            self.help = !self.help;
        }
        let on = cx.full_screen;
        if theme::tool(ui, Icon::FullScreen, on, "Full screen (F11)").clicked() {
            cx.requests.push(ViewRequest::FullScreen(!on));
        }
        let (icon, hint, wish) = if cx.own_window {
            (Icon::Dock, "Back to the main window", ViewRequest::Dock)
        } else {
            (Icon::OwnWindow, "Own window", ViewRequest::TearOff)
        };
        if theme::tool(ui, icon, false, hint).clicked() {
            cx.requests.push(wish);
        }
        if theme::tool(ui, theme::Close, false, "Close study").clicked() {
            cx.requests.push(ViewRequest::Close);
        }
    }

    /// How the view is divided, and how many images of a series are side by side.
    pub(super) fn layout_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let icon = Icon::Grid(self.grid.rows().min(4), self.grid.columns().min(4));
        bar::menu(ui, "Windows", icon, "Windows", false, |ui| {
            for (rows, columns) in LAYOUTS {
                let on = self.grid == Grid::new(rows, columns);
                let hint = format!("Layout {rows} x {columns}");
                if theme::tool(ui, Icon::Grid(rows, columns), on, &hint).clicked() {
                    self.set_layout(rows, columns, cx.services);
                    ui.close();
                }
            }
            ui.separator();
            if let Some(grid) = grid_menu(ui, "Other Layout", "Layout", self.grid) {
                self.set_layout(grid.rows(), grid.columns(), cx.services);
            }
            let images = self.active().map(Content::grid);
            ui.add_enabled_ui(images.is_some(), |ui| {
                let now = images.unwrap_or_default();
                if let Some(grid) = grid_menu(ui, "Image Tiling", "Images", now) {
                    self.set_images(grid.rows(), grid.columns());
                }
            });
            ui.menu_button("Hanging Protocol", |ui| self.protocol_entries(ui, cx));
        });
    }

    fn series_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let now = self.tile_series(self.active);
        let hint = "Series of the active view";
        let mut chosen = None;
        bar::menu(ui, "Series", Icon::Series, hint, false, |ui| {
            for (forward, name) in [(false, "Previous Series"), (true, "Next Series")] {
                let key = if forward {
                    "series.next"
                } else {
                    "series.before"
                };
                let key = keys::of(key);
                if ui.add(Button::new(name).shortcut_text(key)).clicked() {
                    chosen = self.series_beside(forward);
                }
            }
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                for s in self.series.iter().filter(|s| is_shown(s)) {
                    let images = crate::browser::count(s.frame_count.into(), "image", "images");
                    let button = Button::selectable(now == Some(s.id), series_title(s));
                    if ui.add(button.shortcut_text(images)).clicked() {
                        chosen = Some(s.id);
                    }
                }
            });
        });
        if let Some(id) = chosen {
            self.show_series(self.active, id, cx.services);
        }
    }

    fn volume_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let series = self.active().map(|c| (c.row.id, c.row.frame_count > 1));
        ui.add_enabled_ui(series.is_some(), |ui| {
            let hint = "The series of the active view in another way";
            bar::menu(ui, "2D/3D", Icon::Volume, hint, false, |ui| {
                self.volume_entries(ui, cx);
            });
        });
    }

    fn volume_entries(&self, ui: &mut Ui, cx: &ViewContext) {
        let series = self.active().map(|c| (c.row.id, c.row.frame_count > 1));
        ui.add_enabled_ui(series.is_some(), |ui| {
            ui.scope(|ui| {
                use feature::{Command as C, Kind, Request};
                let Some((id, several)) = series else {
                    return;
                };
                if self.active().is_some_and(Content::is_changed) {
                    ui.colored_label(theme::WARN, super::ORIGINALS);
                }
                let planes = self.active().map(|c| c.planes(None));
                let whole = planes.clone().map(feature::Planes::whole);
                let Some(whole) = whole else {
                    return;
                };
                let button = Button::new("2D Orthogonal MPR");
                if let Some(planes) = planes
                    && ui.add_enabled(several, button).clicked()
                {
                    cx.services
                        .ask(Request::To(Kind::Mpr, C::OpenPlanes(planes)));
                    ui.close();
                }
                for (name, kind, command) in [
                    ("3D MPR", Kind::Mpr, C::OpenPlanes(whole.clone())),
                    ("3D Curved-MPR", Kind::Cpr, C::OpenSeries(id)),
                    (
                        "3D MIP",
                        Kind::Volume3d,
                        C::OpenVolume(whole.clone(), false),
                    ),
                    (
                        "3D Volume Rendering",
                        Kind::Volume3d,
                        C::OpenVolume(whole, true),
                    ),
                    ("3D Endoscopy", Kind::Volume3d, C::OpenEndoscopy(id)),
                ] {
                    if ui.add_enabled(several, Button::new(name)).clicked() {
                        cx.services.ask(Request::To(kind, command));
                        ui.close();
                    }
                }
            });
        });
    }

    /// The three planes of the patient. The one that the images have is marked, the others
    /// are made by MPR.
    fn orientation(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let now = self.active().and_then(Content::seen_from);
        let cells = VIEWS.map(|(v, name)| (v, Icon::Plane(v), now == Some(v), name));
        if let Some(view) = bar::segments(ui, cells) {
            self.show_planes(view, cx);
        }
    }

    /// In MPR, unless the images are like that already.
    pub(super) fn show_planes(&self, view: View, cx: &ViewContext) {
        let now = self.active().and_then(Content::seen_from);
        let planes = Some(view).filter(|v| now != Some(*v));
        if let Some((view, content)) = planes.zip(self.active()) {
            use feature::{Command as C, Kind, Request};
            let planes = content.planes(Some(view));
            cx.services
                .ask(Request::To(Kind::Mpr, C::OpenPlanes(planes)));
        }
    }

    /// Another series over that of the active tile.
    fn fusion_tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        const WIDTH: f32 = 116.0;
        let now = self.active().and_then(Content::over).map(Over::name);
        let mut chosen = None;
        let mut edit = false;
        bar::rows(ui, |ui| {
            ui.set_min_width(WIDTH);
            let shown = now.as_deref().unwrap_or(OFF);
            bar::popup(ui, "Series on top", shown, WIDTH, false, |ui| {
                chosen = self.series_on_top(ui);
            });
            let mut unused = 0.5;
            let mut over = self.active_mut().and_then(Content::over_mut);
            ui.add_enabled_ui(over.is_some(), |ui| {
                ui.spacing_mut().slider_width = WIDTH;
                let opacity = over.as_mut().map_or(&mut unused, |o| &mut o.opacity);
                let slider = ui.add(Slider::new(&mut *opacity, 0.0..=1.0).show_value(false));
                let (enabled, percent) = (ui.is_enabled(), f64::from(*opacity) * 100.0);
                slider.widget_info(|| WidgetInfo::slider(enabled, percent, "Opacity on top"));
                slider.on_hover_text(format!("Opacity of the series on top: {percent:.0} %"));
            });
            let ready = over.and_then(|o| {
                let volume = Arc::clone(o.volume()?);
                Some((volume, o))
            });
            ui.add_enabled_ui(ready.is_some(), |ui| {
                bar::popup(
                    ui,
                    "Window and colours on top",
                    "Window & CLUT",
                    WIDTH,
                    true,
                    |ui| {
                        if let Some((volume, over)) = ready {
                            edit = look_on_top(ui, &volume, over);
                        }
                        if edit {
                            ui.close();
                        }
                    },
                );
            });
        });
        if edit {
            self.edit_opacity();
        }
        if let Some(series) = chosen {
            self.lay_over(series, cx);
        }
    }

    /// What can be laid over the active tile. Returns what was clicked: a series, or none.
    pub(super) fn series_on_top(&self, ui: &mut Ui) -> Option<Option<SeriesId>> {
        let now = self.active().and_then(Content::over).map(|o| o.row.id);
        let mut chosen = None;
        if ui.selectable_label(now.is_none(), OFF).clicked() {
            chosen = Some(None);
        }
        let others = self.fusable(self.active);
        if others.is_empty() {
            ui.weak("There is no other series with several images");
        }
        for s in others {
            let on = now == Some(s.id);
            if ui.selectable_label(on, in_list(s)).clicked() && !on {
                chosen = Some(Some(s.id));
            }
        }
        chosen
    }

    /// Over the active tile.
    pub(super) fn lay_over(&mut self, series: Option<SeriesId>, cx: &ViewContext) {
        match series {
            Some(series) => self.fuse(self.active, series, cx.services),
            None => self.end_fusion(self.active),
        }
    }

    /// The images of the active tile together with those after them.
    fn slab_tools(&mut self, ui: &mut Ui) {
        const WIDTH: f32 = 104.0;
        let count = self.active().map_or(0, |c| c.viewport.frame_count());
        let now = self.active().and_then(Content::slab);
        let mut chosen = now;
        let mut images = self.images_of_slab(ui);
        bar::rows(ui, |ui| {
            ui.set_min_width(WIDTH);
            let shown = now.map_or(OFF, |s| long_name(s.kind));
            bar::popup(ui, "Thick slab", shown, WIDTH, false, |ui| {
                chosen = self.kinds_of_slab(ui);
            });
            ui.add_enabled_ui(now.is_some(), |ui| {
                ui.spacing_mut().slider_width = WIDTH;
                let range = Slab::range(count);
                let slider = Slider::new(&mut images, range)
                    .logarithmic(true)
                    .show_value(false);
                let slider = ui.add(slider);
                let enabled = ui.is_enabled();
                slider.widget_info(|| {
                    WidgetInfo::slider(enabled, images as f64, "Images in the slab")
                });
                if slider.on_hover_text("Images in the slab").changed() {
                    chosen = now.map(|s| Slab { images, ..s });
                }
                let height = ui.spacing().interact_size.y;
                let (place, _) = ui.allocate_exact_size(vec2(WIDTH, height), Sense::hover());
                let text = format!("{images} images");
                let words = theme::line(ui, &text, theme::SMALL, theme::TEXT, WIDTH);
                let at = place.center() - words.size() / 2.0;
                ui.painter().galley(at, words, theme::TEXT);
            });
        });
        if chosen != now {
            ui.data_mut(|d| d.insert_temp(slab_id(), images));
            self.set_slab(chosen);
        }
    }

    fn images_of_slab(&self, ui: &Ui) -> usize {
        let range = Slab::range(self.active().map_or(0, |c| c.viewport.frame_count()));
        let usual = USUAL.clamp(*range.start(), *range.end());
        let kept = ui.data(|d| d.get_temp::<usize>(slab_id()));
        let now = self.active().and_then(Content::slab);
        now.map_or(kept.unwrap_or(usual), |s| s.images)
    }

    /// Returns the slab as it is, or the one that was clicked.
    pub(super) fn kinds_of_slab(&self, ui: &mut Ui) -> Option<Slab> {
        let now = self.active().and_then(Content::slab);
        let images = self.images_of_slab(ui);
        let mut chosen = now;
        if ui.selectable_label(now.is_none(), OFF).clicked() {
            chosen = None;
        }
        for kind in SlabKind::ALL {
            let on = now.is_some_and(|s| s.kind == kind);
            if ui.selectable_label(on, long_name(kind)).clicked() {
                chosen = Some(Slab { kind, images });
            }
        }
        chosen
    }

    /// In the active tile.
    pub(super) fn set_slab(&mut self, slab: Option<Slab>) {
        if let Some(content) = self.active_mut().filter(|c| c.slab() != slab) {
            content.set_slab(slab);
        }
    }

    /// The tools as Horos shows them: the icons, and below them the button they are for.
    fn mouse(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let id = egui::Id::unique("mouse button that is set");
        let mut right = ui.data(|d| d.get_temp(id)).unwrap_or(false);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            let row = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let buttons = cx.settings.mouse;
                let drawing = self.rois.tool().is_some() && !right;
                let now = if right { buttons.right } else { buttons.left };
                let tools = MouseTool::ALL.map(|tool| {
                    (
                        tool,
                        Icon::Mouse(tool),
                        tool == now && !drawing,
                        tool.hint(),
                    )
                });
                if let Some(tool) = bar::segments(ui, tools) {
                    if right {
                        cx.settings.mouse.right = tool;
                    } else {
                        cx.settings.mouse.left = tool;
                        self.rois.set_tool(None);
                    }
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                if self.rois.button(ui, &mut cx.settings.rois) {
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                if let Some(back) = self.rois.take_undo() {
                    self.undo(back);
                }
            };
            if is_in_menu(ui) {
                ui.vertical(row);
            } else {
                ui.horizontal(row);
            }
            ui.horizontal(|ui| {
                bar::small(ui);
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.radio_value(&mut right, false, "Left Button");
                ui.radio_value(&mut right, true, "Right Button");
            });
        });
        ui.data_mut(|d| d.insert_temp(id, right));
    }

    pub(super) fn link_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let before = cx.settings.clone();
        let open = bar::menu(ui, "Link", Icon::Link, "Link", true, |ui| {
            let s = &mut *cx.settings;
            ui.checkbox(&mut s.sync_position, "Position");
            self.sync_entries(ui, s);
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

    fn window_tools(&mut self, ui: &mut Ui) {
        const NAMES: f32 = 42.0;
        const MENU: f32 = 112.0;
        bar::rows(ui, |ui| {
            ui.horizontal(|ui| {
                bar::row_name(ui, "WL/WW:", NAMES);
                self.window_menu(ui, MENU);
            });
            ui.horizontal(|ui| {
                bar::row_name(ui, "CLUT:", NAMES);
                self.color_menu(ui, MENU);
            });
            ui.horizontal(|ui| self.window_fields(ui));
        });
    }

    fn color_menu(&mut self, ui: &mut Ui, width: f32) {
        const NONE: &str = "No CLUT";
        let mut chosen = None;
        let now = self.active().map(|c| c.viewport.state().clut.clone());
        let shown = match &now {
            Some(Clut::Named(name)) => name.as_str(),
            _ => NONE,
        };
        bar::popup(ui, "CLUT", shown, width, false, |ui| {
            let gray = now == Some(Clut::Gray);
            if ui.selectable_label(gray, NONE).clicked() {
                chosen = Some(Clut::Gray);
            }
            ui.separator();
            let height = ui.ctx().content_rect().height() * 0.6;
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| {
                    for name in color_table_names().chain(own_names()) {
                        let (rect, _) = ui.allocate_exact_size(vec2(150.0, 20.0), Sense::hover());
                        let strip =
                            egui::Rect::from_min_size(rect.min + vec2(0.0, 4.0), vec2(48.0, 12.0));
                        if let Some(table) = color_table(name) {
                            color_strip(ui, strip, table);
                        }
                        let on = matches!(&now, Some(Clut::Named(n)) if n.as_str() == name);
                        let place = rect.with_min_x(strip.right() + 6.0);
                        if ui.put(place, Button::selectable(on, name)).clicked() {
                            chosen = Some(Clut::Named(name.into()));
                        }
                    }
                });
            self.own_colour_entries(ui);
            if chosen.is_some() {
                ui.close();
            }
        });
        if let Some(clut) = chosen {
            self.apply(Command::SetClut(clut));
        }
    }

    /// Level and width as numbers, to type or to drag.
    pub(super) fn window_fields(&mut self, ui: &mut Ui) {
        let unit = self.window_unit();
        let Some(content) = self.active_mut() else {
            return;
        };
        let Some(now) = content.viewport.windowing().map(|w| w.window) else {
            return;
        };
        let mut window = now;
        let wide = now.width * unit.factor;
        // Other digits must not move the buttons behind them, or even the images.
        let least = std::mem::replace(&mut ui.spacing_mut().interact_size.x, 77.0);
        let speed = (wide / 200.0).max(0.001);
        let decimals = if wide < 20.0 { 2 } else { 0 };
        for name in ["Level", "Width"] {
            let value = if name == "Level" {
                &mut window.center
            } else {
                &mut window.width
            };
            let mut shown = *value * unit.factor;
            let field = DragValue::new(&mut shown)
                .speed(speed)
                .max_decimals(decimals)
                .update_while_editing(false);
            let field = ui.add(field.prefix(format!("{} ", &name[..1])));
            if field.drag_started() {
                content.viewport.begin_gesture();
            }
            if field.changed() && shown.is_finite() {
                *value = shown / unit.factor;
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
        if !unit.name.is_empty() {
            ui.colored_label(theme::DIM, unit.name);
        }
    }

    fn window_menu(&mut self, ui: &mut Ui, width: f32) {
        let mut chosen = None;
        let mut add = false;
        let (usual, file) = self.presets();
        let state = self.active().map(|c| c.viewport.state().window);
        let now = self.active().and_then(|c| c.viewport.windowing());
        let now = now.map(|w| w.window);
        let all = usual.iter().chain(&file);
        let preset = all.clone().find(|p| Some(p.window()) == now);
        let shown = match (&state, preset) {
            (Some(WindowChoice::AutoRange), _) => FULL_RANGE,
            (Some(WindowChoice::Fixed(_)), Some(preset)) => &preset.name,
            (Some(WindowChoice::Fixed(_)), None) => "Other",
            _ => AS_IN_FILE,
        };
        bar::popup(ui, "WL/WW", shown, width, false, |ui| {
            for (name, choice) in [
                (AS_IN_FILE, WindowChoice::Default),
                (FULL_RANGE, WindowChoice::AutoRange),
            ] {
                if ui.button(name).clicked() {
                    chosen = Some(Command::SetWindow(choice));
                }
            }
            if ui.button("Add Current WL/WW\u{2026}").clicked() {
                add = true;
                ui.close();
            }
            chosen = self.function_entries(ui).or(chosen.take());
            let mut number = 0;
            for list in [&usual, &file] {
                if list.is_empty() {
                    continue;
                }
                ui.separator();
                for p in list {
                    let text = self.preset_text(p);
                    number += 1;
                    let key = keys::PRESETS.get(number - 1);
                    let key = key.map(|id| keys::of(id)).unwrap_or_default();
                    if ui.add(Button::new(text).shortcut_text(key)).clicked() {
                        chosen = Some(Command::SetWindowValues(p.window()));
                    }
                }
            }
        });
        if add {
            self.add_window();
        }
        if let Some(command) = chosen {
            self.apply(command);
            ui.close();
        }
    }
}

fn annotations(ui: &mut Ui, cx: &mut ViewContext) {
    let now = cx.settings.level();
    let mut chosen = now;
    bar::group(ui, "Annotations", |ui| {
        bar::rows(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for row in [
                [
                    (Annotations::None, "None", "Nothing on the images"),
                    (
                        Annotations::Graphic,
                        "Graphic",
                        "Lines, letters and scale bars",
                    ),
                ],
                [
                    (
                        Annotations::Basic,
                        "Basic",
                        "Without the name of the patient",
                    ),
                    (Annotations::Full, "Full", "All corners, as in Horos"),
                ],
                [
                    (
                        Annotations::Simple,
                        "Simple",
                        "Who it is, when, which image and its window",
                    ),
                    (Annotations::Simple, "", ""),
                ],
            ] {
                ui.horizontal(|ui| {
                    for (level, name, hint) in row.into_iter().filter(|r| !r.1.is_empty()) {
                        let radio = egui::RadioButton::new(now == level, name);
                        let width = if is_in_menu(ui) { 80.0 } else { 56.0 };
                        let size = vec2(width, ui.spacing().interact_size.y);
                        let layout = egui::Layout::left_to_right(egui::Align::Center);
                        let radio = ui.allocate_ui_with_layout(size, layout, |ui| {
                            ui.set_min_width(width);
                            ui.add(radio)
                        });
                        if radio.inner.on_hover_text(hint).clicked() {
                            chosen = level;
                        }
                    }
                });
            }
        });
    });
    if chosen != now {
        cx.settings.set_level(chosen);
        cx.requests.push(ViewRequest::SaveSettings);
    }
}

impl StudyView {
    fn key_tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        bar::rows(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            let images = self.active().map(|c| &c.key_images);
            let count = images.map_or(0, KeyImages::count);
            let any = count > 0;
            let mut only = images.is_some_and(KeyImages::only);
            ui.horizontal(|ui| {
                let mut on = self.active().is_some_and(Content::is_key);
                let mark = ui.checkbox(&mut on, "Key Image");
                let enabled = ui.is_enabled();
                mark.widget_info(|| {
                    WidgetInfo::selected(Role::CheckBox, enabled, on, keys::told("Key image (K)"))
                });
                if mark.on_hover_text(keys::told("Key image (K)")).changed() {
                    self.toggle_key(cx.services);
                }
                ui.label(count.to_string())
                    .on_hover_text("Key images of the series");
            });
            let shown = if only { "Key Images" } else { "All Images" };
            bar::popup(ui, "Key images", shown, 112.0, true, |ui| {
                ui.add_enabled_ui(any || only, |ui| {
                    if ui.button(keys::told("Next (N)")).clicked() {
                        self.step_to_key(true);
                    }
                    if ui.button(keys::told("Previous (P)")).clicked() {
                        self.step_to_key(false);
                    }
                    if ui.checkbox(&mut only, "Key images only").changed() {
                        self.show_only_keys(only, cx.services);
                    }
                });
            });
        });
    }

    fn browse(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let several = self.active().is_some_and(|c| c.viewport.frame_count() > 1);
        ui.add_enabled_ui(several, |ui| {
            let on = self.active().is_some_and(Content::playing);
            let (name, icon, hint) = if on {
                ("Stop", Icon::Stop, "Stop (space bar)")
            } else {
                ("Browse", Icon::Play, "Play (space bar)")
            };
            if bar::button(ui, name, icon, on, hint).clicked() {
                self.toggle_cine(ui.ctx(), cx.settings.cine_rate);
            }
        });
    }

    /// Loop and speed, and the rest of what can be set in a menu.
    pub(super) fn rate(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        const WIDTH: f32 = 128.0;
        let now = clock(ui.ctx());
        let usual = cx.settings.cine_rate;
        bar::rows(ui, |ui| {
            ui.set_min_width(WIDTH);
            let playing = self.active().is_some_and(Content::playing);
            let real = self.active().and_then(|c| c.player.as_ref()?.behind());
            let mut rate = usual;
            let mut mode = CineMode::Loop;
            if let Some(content) = self.active_mut().filter(|c| c.speed_known()) {
                let cine = &content.player(usual).cine;
                (rate, mode) = (cine.rate(), cine.mode());
            }
            ui.horizontal(|ui| {
                let mut again = mode != CineMode::Once;
                let loops = ui.checkbox(&mut again, "Loop");
                if loops.changed()
                    && let Some(content) = self.active_mut()
                {
                    mode = if again {
                        CineMode::Loop
                    } else {
                        CineMode::Once
                    };
                    content.player(usual).cine.set_mode(mode, now);
                }
                // The speed that is reached, when it is clearly lower.
                let (rate, color) = match real.filter(|_| playing) {
                    Some(real) => (real, theme::WARN),
                    None => (rate, theme::TEXT),
                };
                let text = RichText::new(format!("{rate:.0} im/s")).color(color);
                // A place of a fixed size, so that nothing moves when the number changes.
                let height = ui.spacing().interact_size.y;
                let size = vec2(WIDTH - ui.min_rect().width() - 6.0, height);
                let (place, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let right = egui::Layout::right_to_left(egui::Align::Center);
                let builder = egui::UiBuilder::new().max_rect(place).layout(right);
                ui.scope_builder(builder, |ui| ui.label(text));
            });
            ui.spacing_mut().slider_width = WIDTH;
            let slider = Slider::new(&mut rate, Cine::MIN_RATE..=MAX_RATE)
                .logarithmic(true)
                .show_value(false);
            let slider = ui.add(slider);
            let enabled = ui.is_enabled();
            slider.widget_info(|| WidgetInfo::slider(enabled, rate, "Rate"));
            if slider.on_hover_text("Speed (+ and -)").changed()
                && let Some(content) = self.active_mut()
            {
                content.set_speed(rate.round().max(Cine::MIN_RATE), now, cx);
            }
            let shown = match mode {
                CineMode::Loop => "Again from the start",
                CineMode::Bounce => "Back and forth",
                CineMode::Once => "Once",
            };
            bar::popup(ui, "Cine", shown, WIDTH, true, |ui| self.cine_menu(ui, cx));
        });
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
