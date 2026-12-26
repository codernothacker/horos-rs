//! Filters, subtraction and other changes of the images: their entries in the menus, the
//! pills above the dock, and the panels that float at the right.

use super::controls::{self, Panel, Stage};
use super::less::{How, Mode};
use super::navigator::{HEIGHT, Navigator};
use super::order::By;
use super::own::{Editing, Reading};
use super::{Content, StudyView, ViewContext, ViewRequest};
use crate::look::widgets::{self, segment};
use crate::look::{self, DIM, Glyph, search};
use crate::roi::{Place, derived};
use crate::tasks::Services;
use crate::theme;
use eframe::egui::{
    self, Align2, Area, DragValue, Id, Order as Layer, Response, Role, ScrollArea, Slider,
    TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use viewer_engine::{
    CancelToken, Channel, Command, Kernel, LARGEST_WEIGHT, Limits, LoadedFrame, MOST_SHIFT,
    find_shift,
};
use viewer_library::SeriesId;
use viewer_types::{FrameRef, Pixels, Vec3, Window};

/// Above the images, and what is on its way for them.
#[derive(Default)]
pub struct Tools {
    editor: Option<Editor>,
    /// What the user makes, see `own.rs`.
    pub(super) own: Option<Editing>,
    pub(super) reading: Option<Reading>,
    pub(super) wants_file: bool,
    /// The magnifying glass is switched on.
    pub(super) magnifier: bool,
    pub(super) navigator_on: bool,
    navigator: Option<Navigator>,
    matrix_on: bool,
    matrix: Option<Navigator>,
    pub(super) position_on: bool,
    /// The room that they had last at the right edge.
    aside: f32,
    /// How high the card above the dock was last.
    pub(super) card: f32,
    /// There is room for one of them only.
    one: bool,
    /// The panel moves the series on top and not the images.
    moves_top: bool,
    finding: Option<Finding>,
    /// Why no shift was found, and for which series.
    trouble: Option<(SeriesId, String)>,
}

/// The kernel that is typed, and which of the own ones it was.
struct Editor {
    kernel: Kernel,
    was: Option<String>,
    trouble: Option<&'static str>,
}

/// A shift of the mask is worked out on another thread.
struct Finding {
    tile: usize,
    series: SeriesId,
    mask: FrameRef,
    found: Receiver<Result<[f64; 2], String>>,
    cancel: CancelToken,
}

impl Drop for Finding {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Tools {
    /// Call it after the card was drawn.
    pub(super) fn note_card(&mut self, ui: &Ui) {
        let high = ui.min_rect().height();
        if (std::mem::replace(&mut self.card, high) - high).abs() > 0.5 {
            // The strip goes out of the way.
            ui.ctx().request_repaint();
        }
    }

    /// For another panel at the right, where there is room for one only.
    pub(super) fn make_room(&mut self) {
        if self.one {
            self.editor = None;
            self.own = None;
            self.position_on = false;
        }
    }

    pub fn settled(&self) -> bool {
        let navigator = self.navigator.as_ref().filter(|_| self.navigator_on);
        let matrix = self.matrix.as_ref().filter(|_| self.matrix_on);
        let mut small = navigator.into_iter().chain(matrix);
        self.finding.is_none() && small.all(Navigator::settled)
    }
}

/// The entries of "Convert between BW / RGB".
fn colour_names() -> [(Channel, String, String); 4] {
    Channel::ALL.map(|c| {
        (
            c,
            format!("{} -> BW", c.name()),
            format!("BW -> {}", c.name()),
        )
    })
}

/// How far a click moves in the patient: half a pixel, or half of the way to the next image.
fn steps(content: &Content) -> Option<Vec3> {
    let plane = content.file_header()?.geometry?;
    let index = content.viewport.state().frame;
    let between = content.geometry().spacing_at(index);
    let thick = content.file_header()?.slice_thickness;
    let sides = [
        (plane.row_dir, plane.col_spacing),
        (plane.col_dir, plane.row_spacing),
        (plane.normal(), between.or(thick).unwrap_or(1.0)),
    ];
    Some(std::array::from_fn(|axis| {
        let along = sides.iter();
        let main = along.max_by(|a, b| a.0[axis].abs().total_cmp(&b.0[axis].abs()));
        main.map_or(0.5, |m| m.1 / 2.0)
    }))
}

impl StudyView {
    // Menus

    /// Between those of the menu "2D Viewer", with the words of Horos.
    pub(super) fn change_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let active = self.active().is_some();
        ui.add_enabled_ui(active, |ui| {
            search::sub(ui, "Convolution Filters", |ui| self.filter_entries(ui, cx));
            search::sub(ui, "Subtraction", |ui| self.subtraction_entries(ui, cx));
            search::sub(ui, "Convert between BW / RGB", |ui| self.colour_changes(ui));
            search::sub(ui, "Sort By", |ui| {
                let now = self.active().map(Content::order);
                for by in By::ALL {
                    let on = now.is_some_and(|o| o.by == Some(by));
                    let possible = self.active().is_some_and(|c| c.can_sort(by));
                    ui.add_enabled_ui(possible, |ui| {
                        if ui.radio(on, by.name()).clicked()
                            && let Some(content) = self.active_mut()
                        {
                            content.sort(by);
                        }
                    });
                }
            });
            self.series_entries(ui, cx);
        });
        search::sub(ui, "Save as DICOM", |ui| self.save_entries(ui, cx));
        self.panel_entries(ui);
    }

    /// `None` when the images are those of the files. Otherwise whether all of the series can
    /// become a new one.
    fn can_save(&self) -> Option<bool> {
        let content = self.active()?;
        let ready = content.is_changed() || content.slab().is_some();
        // Images of several series have no frame of reference together.
        let one = !super::arranged::is_mixed(content.row.id);
        (ready && content.shown().is_some()).then_some(one)
    }

    fn save_entries(&mut self, ui: &mut Ui, cx: &ViewContext) {
        let can = self.can_save().filter(|_| self.saving.progress().is_none());
        for (all, name) in [(false, "This Image"), (true, "All Images of the Series")] {
            let on = can.is_some_and(|series| series || !all);
            let button = ui.add_enabled(on, egui::Button::new(name));
            let button = button
                .on_hover_text("Derived images in this study, as they are on the screen")
                .on_disabled_hover_text("The images are not changed, or are being saved");
            if button.clicked() {
                self.save_changed(all, cx.services);
            }
        }
    }

    /// The active image as it is on the screen, or all of its series, as a new series.
    pub fn save_changed(&mut self, all: bool, services: Services) {
        self.saving.said = None;
        let Some(content) = self.active() else {
            return;
        };
        let Some(made) = content.remade() else {
            self.saving.said = Some(Err("The images are not ready yet.".into()));
            return;
        };
        let images = match all {
            true => (0..made.len()).collect(),
            false => vec![content.viewport.state().frame],
        };
        let place = |i: usize| {
            let entry = content.key_images.entry(i)?;
            let (image, source) = (entry.image, entry.source.clone());
            Some((Place { image, source }, i))
        };
        // Each place with its image.
        let (places, images) = Vec::into_iter(images).filter_map(place).unzip();
        let order = derived::Order {
            study: self.study,
            title: super::fusion::name(&content.row),
            places,
            grown: None,
            view: Some(derived::View {
                made,
                images,
                window: content.viewport.windowing(),
            }),
        };
        self.saving
            .start(order, services.library.clone(), &services.tasks.bus);
    }

    pub fn saving(&self) -> &derived::Saving {
        &self.saving
    }

    fn saving_card(&mut self, ui: &mut Ui) {
        ui.set_width(250.0);
        let mut open = true;
        head(ui, "Save as DICOM", &mut open);
        if let Some((done, all)) = self.saving.progress() {
            ui.label(format!("Image {} of {all}", (done + 1).min(all)));
            ui.add(egui::ProgressBar::new(done as f32 / all.max(1) as f32));
            open &= !word(ui, 30.0, "Cancel", "Nothing is saved then").clicked();
            if !open {
                self.saving.cancel();
            }
            ui.ctx().request_repaint_after_secs(0.1);
            return;
        }
        match &self.saving.said {
            Some(Ok(text)) => ui.label(text),
            Some(Err(why)) => ui.colored_label(theme::ERROR, why),
            None => return,
        };
        if !open {
            self.saving.said = None;
        }
    }

    fn series_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let several = self.active().is_some_and(|c| c.viewport.frame_count() > 1);
        let mut flipped = self.active().is_some_and(|c| c.order().flipped);
        ui.add_enabled_ui(several, |ui| {
            if ui.checkbox(&mut flipped, "Flip Series").clicked()
                && let Some(content) = self.active_mut()
            {
                content.flip_series(cx.services.loader);
            }
        });
        // Horos has one setting for all images.
        let has_lut = self.active().is_some_and(Content::has_voi_lut);
        ui.add_enabled_ui(has_lut, |ui| {
            if ui
                .checkbox(&mut cx.settings.use_voi_lut, "Use VOI LUT")
                .clicked()
            {
                cx.requests.push(ViewRequest::SaveSettings);
            }
        });
        let suv = self.active().and_then(Content::file_header);
        let suv = suv.is_some_and(|h| h.suv_factor.is_some() && !h.color);
        let mut on = suv && self.active().is_some_and(|c| !c.changes.file_unit);
        ui.add_enabled_ui(suv, |ui| {
            if ui.checkbox(&mut on, "Convert from/to SUV").clicked()
                && let Some(content) = self.active_mut()
            {
                content.in_file_unit(!on);
            }
        });
        let fused = self.active().is_some_and(|c| c.over().is_some());
        let mut flat = self.active().is_some_and(Content::is_flat);
        ui.add_enabled_ui(fused, |ui| {
            if ui.checkbox(&mut flat, "Flatten Fused Image").clicked()
                && let Some(content) = self.active_mut()
            {
                content.set_flat(flat);
            }
        });
    }

    fn panel_entries(&mut self, ui: &mut Ui) {
        let several = self.active().is_some_and(|c| c.viewport.frame_count() > 1);
        ui.add_enabled_ui(several || self.tools.navigator_on, |ui| {
            ui.checkbox(&mut self.tools.navigator_on, "Navigator Panel");
        });
        let placed = self.active().and_then(Content::file_header);
        let placed = placed.is_some_and(|h| h.geometry.is_some());
        ui.add_enabled_ui(placed || self.tools.position_on, |ui| {
            let mut on = self.tools.position_on;
            if ui.checkbox(&mut on, "3D Position Panel").clicked() {
                self.show_position(on);
            }
        });
    }

    /// For the menu, the tests and `--flow`.
    pub fn show_position(&mut self, on: bool) {
        if on {
            self.tools.make_room();
        }
        self.tools.position_on = on;
    }

    fn all_filters(&self, cx: &ViewContext) -> Vec<Kernel> {
        let mut all = cx.settings.filters.clone();
        all.sort_by_key(|k| k.name.to_lowercase());
        // One of them can stand in for one of Horos.
        let known = Kernel::known();
        all.extend(known.into_iter().filter(|k| {
            let same = |own: &Kernel| own.name == k.name;
            !cx.settings.filters.iter().any(same)
        }));
        all
    }

    fn filter_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let now = self.active().and_then(Content::filter).cloned();
        let one = self.active().is_some_and(Content::filters_one);
        let mut chosen = None;
        if ui.radio(now.is_none(), "No Filter").clicked() {
            chosen = Some(None);
        }
        ui.separator();
        for kernel in self.all_filters(cx) {
            if ui
                .radio(now.as_ref() == Some(&kernel), &kernel.name)
                .clicked()
            {
                chosen = Some(Some(kernel));
            }
        }
        ui.separator();
        if let Some(filter) = chosen {
            self.choose_filter(filter, one);
        }
        if ui.button("Add a Filter\u{2026}").clicked() {
            self.edit_filter(now);
            ui.close();
        }
    }

    /// The pill for it comes, too.
    fn choose_filter(&mut self, filter: Option<Kernel>, one: bool) {
        if filter.is_some() {
            self.rois.set_tool(None);
            self.extra = Some(Panel::Filter);
        }
        if let Some(content) = self.active_mut() {
            content.set_filter(filter, one);
        }
    }

    pub(super) fn edit_filter(&mut self, kernel: Option<Kernel>) {
        let was = kernel.as_ref().map(|k| k.name.clone());
        self.tools.make_room();
        self.tools.editor = Some(Editor {
            kernel: kernel.unwrap_or_else(|| Kernel::identity(3)),
            was,
            trouble: None,
        });
    }

    fn subtraction_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let possible = self.active().is_some_and(Content::can_subtract);
        let mut on = self.active().is_some_and(|c| c.subtraction().is_some());
        ui.add_enabled_ui(possible || on, |ui| {
            if ui.checkbox(&mut on, "Subtract").clicked() {
                self.subtract(on, cx);
            }
            if ui.button("New Mask").clicked() {
                self.new_mask(cx);
            }
            ui.add_enabled_ui(on, |ui| {
                if ui.button("Find Shift of the Mask").clicked() {
                    self.find_shift(ui.ctx());
                }
                let mut sharp = self.is_sharpened();
                if ui.checkbox(&mut sharp, "Sharpen").clicked() {
                    self.sharpen(sharp);
                }
            });
        });
        search::sub(ui, "Subtract a Series", |ui| {
            self.less_entries(ui, Mode::Less, cx.services)
        });
        search::sub(ui, "Join a Series", |ui| {
            for mode in &Mode::ALL[1..] {
                search::sub(ui, mode.name(), |ui| {
                    self.less_entries(ui, *mode, cx.services)
                });
            }
        });
    }

    /// Those that can be taken off the images of the active tile, or joined with them.
    fn less_entries(&mut self, ui: &mut Ui, mode: Mode, services: Services) {
        let same = |c: &&Content| c.less().is_some_and(|h| h.mode.is_like(mode));
        let now = self.active().filter(same);
        let now = now.and_then(Content::over).map(|o| o.row.id);
        let grey = self.active().and_then(Content::has_colours) == Some(false);
        let all = self.fusable(self.active).into_iter().filter(|_| grey);
        let all: Vec<_> = all.map(|r| (r.id, super::fusion::name(r))).collect();
        if all.is_empty() {
            ui.colored_label(DIM, "There is no other series with several grey images");
        }
        for (id, name) in all {
            if ui.radio(now == Some(id), name).clicked() {
                self.join_series(id, mode, services);
            }
        }
        if now.is_some() && ui.radio(false, "None").clicked() {
            self.end_fusion(self.active);
        }
    }

    /// Takes another series off the images of the active tile, each where it is in the patient.
    pub fn subtract_series(&mut self, series: SeriesId, services: Services) {
        self.join_series(series, Mode::Less, services);
    }

    /// The same for the other ways of joining two series.
    pub fn join_series(&mut self, series: SeriesId, mode: Mode, services: Services) {
        self.rois.set_tool(None);
        self.extra = Some(Panel::Subtract);
        let there = self.active().and_then(Content::over).map(|o| o.row.id);
        if there != Some(series) {
            // It keeps its place when it lies on top already.
            self.fuse(self.active, series, services);
        }
        if let Some(content) = self.active_mut() {
            let how = content.less().unwrap_or_default();
            if !how.mode.is_like(mode) || there != Some(series) {
                content.set_less(Some(How { mode, ..how }));
            }
        }
    }

    fn less_card(&mut self, ui: &mut Ui, height: f32) {
        let Some(content) = self.active() else {
            return;
        };
        let (Some(how), Some(over)) = (content.less(), content.over()) else {
            return;
        };
        let (name, mut new) = (over.name(), Some(how));
        let hounsfield = content
            .file_header()
            .is_some_and(|h| h.unit == viewer_engine::PixelUnit::Hounsfield);
        let subtracts = how.mode == Mode::Less;
        let mut place = false;
        ui.horizontal(|ui| {
            for mode in Mode::ALL {
                let on = how.mode.is_like(mode);
                if segment(ui, height, mode.name(), on).clicked() {
                    new = (!on).then_some(How { mode, ..how });
                }
            }
            ui.colored_label(DIM, name);
            ui.add_space(8.0);
            let mut limited = how.limits.is_some() && subtracts;
            ui.add_enabled_ui(hounsfield && subtracts, |ui| {
                let hint = "Everything that is not between these limits becomes air";
                let limits = ui.checkbox(&mut limited, "Only between limits");
                if limits.on_hover_text(hint).clicked() {
                    new = Some(How {
                        limits: limited.then(Limits::default),
                        ..how
                    });
                }
            });
            let words = "Move\u{2026}";
            place = word(
                ui,
                height,
                words,
                "The other series is moved with the 3D Position Panel",
            )
            .clicked();
        });
        let shown = new.as_mut().filter(|_| subtracts);
        if let Some(limits) = shown.and_then(|n| n.limits.as_mut()) {
            ui.horizontal(|ui| {
                for (name, [least, most]) in [
                    ("Image", &mut limits.image),
                    ("Other series", &mut limits.other),
                    ("Difference", &mut limits.difference),
                ] {
                    ui.label(name);
                    for (v, end) in [(&mut *least, "at least"), (&mut *most, "at most")] {
                        let field = DragValue::new(v).range(-1024.0..=4000.0).speed(2.0);
                        let field = field.max_decimals(0).update_while_editing(false);
                        ui.add(field).on_hover_text(format!("{name}, {end}, HU"));
                    }
                    *most = most.max(*least);
                }
            });
            ui.horizontal(|ui| {
                let mut bone = limits.bone.is_some();
                if ui.checkbox(&mut bone, "Bone above").clicked() {
                    limits.bone = bone.then_some(Limits::BONE);
                }
                if let Some(v) = &mut limits.bone {
                    let field = DragValue::new(v).range(-1024.0..=4000.0).speed(2.0);
                    let field = field.max_decimals(0).update_while_editing(false);
                    ui.add(field).on_hover_text("Bone of the other series, HU");
                }
            });
        }
        if new.is_none() {
            // It was laid on top only for this.
            self.end_fusion(self.active);
        } else if new != Some(how)
            && let Some(content) = self.active_mut()
        {
            content.set_less(new);
        }
        if place {
            self.tools.moves_top = true;
            self.show_position(true);
        }
        ui.horizontal(|ui| self.contrast_of_subtraction(ui));
    }

    /// The second image is the mask at first, as in Horos.
    pub fn subtract(&mut self, on: bool, cx: &ViewContext) {
        self.subtract_with(on.then_some(1), cx.services.loader);
    }

    /// `mask` is a place in the series.
    pub fn subtract_with(&mut self, mask: Option<usize>, loader: &viewer_engine::FrameLoader) {
        self.tools.finding = None;
        self.tools.trouble = None;
        if mask.is_some() {
            self.rois.set_tool(None);
            self.extra = Some(Panel::Subtract);
        }
        match (self.active_mut(), mask) {
            (Some(content), Some(mask)) => content.set_mask(mask, loader),
            (Some(content), None) => content.end_subtraction(),
            _ => {}
        }
    }

    fn new_mask(&mut self, cx: &ViewContext) {
        let now = self.active().map(|c| c.viewport.state().frame);
        self.subtract_with(now, cx.services.loader);
    }

    fn is_sharpened(&self) -> bool {
        self.active().and_then(Content::filter) == Some(&Kernel::sharpen())
    }

    fn sharpen(&mut self, on: bool) {
        if let Some(content) = self.active_mut() {
            content.set_filter(on.then(Kernel::sharpen), false);
        }
    }

    fn colour_changes(&mut self, ui: &mut Ui) {
        let colours = self.active().and_then(Content::has_colours);
        let changes = self.active().map(|c| (c.changes.gray, c.changes.tint));
        let (gray, tint) = changes.unwrap_or_default();
        let flat = self.active().is_some_and(Content::is_flat);
        let mut to_gray = None;
        let mut to_colour = None;
        if ui
            .radio(gray.is_none() && tint.is_none(), "As in the File")
            .clicked()
        {
            (to_gray, to_colour) = (Some(None), Some(None));
        }
        ui.separator();
        ui.add_enabled_ui(colours == Some(true) || flat, |ui| {
            for (channel, name, _) in colour_names() {
                if ui.radio(gray == Some(channel), name).clicked() {
                    to_gray = Some(Some(channel));
                }
            }
        });
        ui.separator();
        ui.add_enabled_ui(colours == Some(false) && !flat, |ui| {
            for (channel, _, name) in colour_names() {
                let on = tint.is_some_and(|t| t.channel == channel);
                if ui.radio(on, name).clicked() {
                    to_colour = Some(Some(channel));
                }
            }
        });
        if let Some(content) = self.active_mut() {
            if let Some(channel) = to_gray {
                content.set_gray(channel);
            }
            if let Some(channel) = to_colour {
                content.set_colour(channel);
            }
        }
    }

    // Work

    /// For the current image against the mask. The whole series then has this shift, as in
    /// Horos.
    pub fn find_shift(&mut self, ctx: &egui::Context) {
        self.tools.trouble = None;
        let Some(content) = self.active() else {
            return;
        };
        let (Some((_, image)), Some(mask)) = (content.shown(), &content.changes.mask) else {
            return;
        };
        let image = Arc::clone(image.before.as_ref().unwrap_or(image));
        let (Some(of), source) = (mask.series.get(0).ready().cloned(), mask.source.clone()) else {
            return;
        };
        let (send, found) = channel();
        let (cancel, ctx) = (CancelToken::default(), ctx.clone());
        let stop = cancel.clone();
        let work = move || {
            let result = shift_between(&image, &of, &stop);
            // Nobody waits for it when the study is closed.
            let _ = send.send(result);
            ctx.request_repaint();
        };
        let started = std::thread::Builder::new()
            .name("mask-shift".into())
            .spawn(work);
        let series = content.row.id;
        if started.is_err() {
            self.tools.trouble = Some((series, "The system gave no thread.".into()));
            return;
        }
        self.tools.finding = Some(Finding {
            tile: self.active,
            series,
            mask: source,
            found,
            cancel,
        });
    }

    /// Takes over what other threads have found. Once in each frame.
    pub(super) fn take_shift(&mut self) {
        let Some(finding) = &self.tools.finding else {
            return;
        };
        let result = match finding.found.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("The search failed unexpectedly.".into()),
        };
        let Some(finding) = self.tools.finding.take() else {
            return;
        };
        let content = self.tiles.get_mut(finding.tile);
        let content = content.and_then(super::Tile::content_mut);
        let same = |c: &&mut Content| {
            let mask = c.changes.mask.as_ref().map(|m| &m.source);
            c.row.id == finding.series && mask == Some(&finding.mask)
        };
        let Some(content) = content.filter(same) else {
            return;
        };
        match (result, content.subtraction()) {
            (Ok(shift), Some((_, how))) => {
                content.set_subtraction(viewer_engine::Subtraction { shift, ..how });
            }
            (Err(why), _) => self.tools.trouble = Some((finding.series, why)),
            _ => {}
        }
    }

    // The pills above the dock

    pub(super) fn filter_group(&mut self, ui: &mut Ui, height: f32, cx: &mut ViewContext) {
        let now = self.active().and_then(Content::filter).cloned();
        let one = self.active().is_some_and(Content::filters_one);
        let shown = now.as_ref().map_or("No Filter", |k| &k.name).to_owned();
        controls::drop_down(ui, height, Glyph::Down, "Convolution Filters", |ui| {
            self.filter_entries(ui, cx);
        });
        ui.label(shown);
        ui.add_space(8.0);
        ui.add_enabled_ui(now.is_some(), |ui| {
            for (wish, words) in [(false, "Whole series"), (true, "This image")] {
                if segment(ui, height, words, now.is_some() && one == wish).clicked()
                    && let Some(content) = self.active_mut()
                {
                    content.set_filter(now.clone(), wish);
                }
            }
            if word(ui, height, "Off", "No Filter").clicked() {
                self.choose_filter(None, false);
            }
        });
        if word(
            ui,
            height,
            "Edit\u{2026}",
            "Edit this filter, or make an own one",
        )
        .clicked()
        {
            self.edit_filter(now);
        }
    }

    pub(super) fn subtraction_card(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        const HEIGHT: f32 = 30.0;
        let possible = self.active().is_some_and(Content::can_subtract);
        let now = self.active().and_then(Content::subtraction);
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if self.active().is_some_and(|c| c.less().is_some()) {
            self.less_card(ui, HEIGHT);
            return;
        }
        ui.horizontal(|ui| {
            ui.add_enabled_ui(possible || now.is_some(), |ui| {
                if segment(ui, HEIGHT, "Subtract", now.is_some()).clicked() {
                    self.subtract(now.is_none(), cx);
                }
                if word(
                    ui,
                    HEIGHT,
                    "New mask",
                    "New Mask: this image is taken off the others",
                )
                .clicked()
                {
                    self.new_mask(cx);
                }
            });
            let words = match now {
                Some((image, _)) => format!("Mask: image {image}"),
                None if possible => "Takes one image off all others of the series".into(),
                None => "Only for a series with several grey images".into(),
            };
            ui.colored_label(DIM, words);
            let Some((_, mut how)) = now else {
                ui.add_space(8.0);
                let hint = "Subtract a Series";
                ui.label(hint);
                controls::drop_down(ui, HEIGHT, Glyph::Down, hint, |ui| {
                    self.less_entries(ui, Mode::Less, cx.services);
                });
                return;
            };
            let before = how;
            ui.add_space(8.0);
            let mut percent = how.part * 100.0;
            ui.spacing_mut().slider_width = 90.0;
            let slider = ui.add(Slider::new(&mut percent, 0.0..=100.0).show_value(false));
            named(&slider, "Part of the mask", percent);
            ui.label(format!("{percent:.0} %"));
            how.part = (percent / 100.0).clamp(0.0, 1.0);
            if how != before
                && let Some(content) = self.active_mut()
            {
                content.set_subtraction(how);
            }
            let mut sharp = self.is_sharpened();
            if ui.checkbox(&mut sharp, "Sharpen").clicked() {
                self.sharpen(sharp);
            }
        });
        let Some((_, mut how)) = self.active().and_then(Content::subtraction) else {
            return;
        };
        let before = how;
        ui.horizontal(|ui| {
            ui.label("Mask shift");
            for (words, hint, by) in [
                ("Left", "The mask one pixel to the left", [-1.0, 0.0]),
                ("Right", "The mask one pixel to the right", [1.0, 0.0]),
                ("Up", "The mask one pixel up", [0.0, -1.0]),
                ("Down", "The mask one pixel down", [0.0, 1.0]),
            ] {
                if word(ui, HEIGHT, words, hint).clicked() {
                    // With shift held a tenth, which is not less than can be seen.
                    let part = if ui.input(|i| i.modifiers.shift) {
                        0.1
                    } else {
                        1.0
                    };
                    for (v, by) in how.shift.iter_mut().zip(by) {
                        *v = ((*v + by * part) * 100.0).round() / 100.0;
                    }
                }
            }
            for (v, name) in how.shift.iter_mut().zip(["right", "down"]) {
                let field = DragValue::new(v)
                    .range(-MOST_SHIFT..=MOST_SHIFT)
                    .speed(0.05)
                    .fixed_decimals(2)
                    .update_while_editing(false);
                let field = ui.add(field);
                field.on_hover_text(format!("Pixels to the {name}, also parts of one"));
            }
            for v in &mut how.shift {
                *v = v.clamp(-MOST_SHIFT, MOST_SHIFT);
            }
            let busy = self.tools.finding.is_some();
            ui.add_enabled_ui(!busy, |ui| {
                let words = if busy { "Searching" } else { "Automatic" };
                if word(ui, HEIGHT, words, "Find Shift of the Mask for this image").clicked() {
                    self.find_shift(ui.ctx());
                }
            });
            if word(ui, HEIGHT, "Zero", "The mask is not moved").clicked() {
                how.shift = [0.0; 2];
            }
        });
        if how != before
            && let Some(content) = self.active_mut()
        {
            content.set_subtraction(how);
        }
        ui.horizontal(|ui| self.contrast_of_subtraction(ui));
        let series = self.active().map(|c| c.row.id);
        if let Some((_, why)) = self.tools.trouble.as_ref().filter(|t| Some(t.0) == series) {
            ui.colored_label(theme::WARN, why);
        }
    }

    fn contrast_of_subtraction(&mut self, ui: &mut Ui) {
        let Some(content) = self.active_mut() else {
            return;
        };
        let start = content.shown().and_then(|(_, f)| f.frame.default_window);
        let now = content.viewport.windowing().map(|w| w.window);
        let (Some(start), Some(now)) = (start, now) else {
            return;
        };
        ui.label("Contrast");
        let mut contrast = (start.width / now.width).clamp(0.1, 20.0);
        ui.spacing_mut().slider_width = 180.0;
        let slider = Slider::new(&mut contrast, 0.1..=20.0)
            .logarithmic(true)
            .show_value(false);
        let slider = ui.add(slider);
        named(&slider, "Contrast of the subtraction", contrast);
        if slider.changed() {
            content.apply(Command::SetWindowValues(Window {
                center: now.center,
                width: start.width / contrast,
            }));
        }
        if word(ui, 30.0, "As at the start", "The first contrast again").clicked() {
            content.apply(Command::SetWindow(viewer_engine::WindowChoice::Default));
        }
    }

    // Panels

    /// How much of the bottom the strip needs.
    pub(super) fn navigator_height(&self) -> f32 {
        if self.tools.navigator_on && self.active().is_some() {
            HEIGHT + 10.0
        } else {
            0.0
        }
    }

    pub(super) fn panels_width(&self) -> f32 {
        self.tools.aside
    }

    pub(super) fn panels(&mut self, ui: &Ui, stage: Stage, cx: &mut ViewContext) {
        self.navigator(ui, stage, cx);
        self.own_logic(cx);
        self.tools.one = stage.all.width() < 1400.0;
        if self.tools.one && self.tools.own.is_some() {
            self.tools.editor = None;
            self.tools.position_on = false;
        }
        let edge = stage.all.right() - stage.size.edge();
        let mut right = edge;
        let top = stage.for_panels(stage.all).top();
        if self.tools.position_on {
            let left = self.floating_card(ui, "3D position", [right, top], stage, |view, ui| {
                view.position_card(ui);
            });
            right = left.map_or(right, |left| left - 12.0);
        }
        if self.tools.editor.is_some() {
            let left = self.floating_card(ui, "own filter", [right, top], stage, |view, ui| {
                view.editor_card(ui, cx);
            });
            right = left.map_or(right, |left| left - 12.0);
        }
        if self.tools.own.is_some() {
            let left = self.floating_card(ui, "own tables", [right, top], stage, |view, ui| {
                view.own_card(ui, cx);
            });
            right = left.map_or(right, |left| left - 12.0);
        }
        if self.saving.progress().is_some() || self.saving.said.is_some() {
            let left = self.floating_card(ui, "saving", [right, top], stage, |view, ui| {
                view.saving_card(ui);
            });
            right = left.map_or(right, |left| left - 12.0);
        }
        let aside = if right < edge {
            stage.all.right() - right
        } else {
            0.0
        };
        if (std::mem::replace(&mut self.tools.aside, aside) - aside).abs() > 0.5 {
            // The texts go out of the way.
            ui.ctx().request_repaint();
        }
    }

    /// It can be moved, and nothing is written below it. Returns where it begins, or nothing if
    /// the user has moved it: then it takes no room at the side.
    fn floating_card(
        &mut self,
        ui: &Ui,
        name: &str,
        [right, top]: [f32; 2],
        stage: Stage,
        content: impl FnOnce(&mut Self, &mut Ui),
    ) -> Option<f32> {
        let size = [stage.all.width() as i32, stage.all.height() as i32];
        let room = stage.for_cards(stage.all);
        let id = Id::unique((name, self.id, size));
        let moved_id = id.with("moved");
        let mut moved = ui.data(|d| d.get_temp::<bool>(moved_id)).unwrap_or(false);
        let mut area = Area::new(id)
            .order(Layer::Middle)
            .pivot(Align2::RIGHT_TOP)
            .default_pos(pos2(right, top))
            .movable(true)
            .constrain_to(room)
            .fade_in(false);
        if !moved {
            // Another card may have come or gone beside it.
            area = area.current_pos(pos2(right, top));
        }
        let area = area.show(ui.ctx(), |ui| {
            controls::style(ui);
            widgets::card(ui, |ui| {
                // The rest of the card is around it.
                let most = (room.height() - 32.0).max(80.0);
                // Not only as high as it was with less in it.
                ui.set_max_height(most);
                ScrollArea::vertical()
                    .max_height(most)
                    .show(ui, |ui| content(self, ui));
            });
        });
        if area.response.dragged() && !moved {
            moved = true;
            ui.data_mut(|d| d.insert_temp(moved_id, true));
        }
        let rect = area.response.rect;
        controls::take(ui.ctx(), rect);
        (!moved).then_some(rect.left())
    }

    fn navigator(&mut self, ui: &Ui, stage: Stage, cx: &mut ViewContext) {
        if !self.tools.navigator_on {
            self.tools.navigator = None;
            return;
        }
        let mut navigator = self.tools.navigator.take();
        let Some(content) = self.active() else {
            return;
        };
        Navigator::follow(&mut navigator, content, cx.services.loader);
        let Some(mut shown) = navigator else {
            return;
        };
        let room = stage.for_panels(stage.all);
        let width = shown.width(room.width() - 2.0 * stage.size.edge());
        let at = pos2(room.center().x, room.bottom() + HEIGHT + 4.0);
        let color = look::of_study(cx.place);
        let usual = cx.settings.shutter;
        let float = self.float("navigator", at, Align2::CENTER_BOTTOM);
        let clicked = float.show(ui, |ui| shown.ui(ui, content, width, color, usual));
        self.tools.navigator = Some(shown);
        if let Some(image) = clicked {
            self.apply(Command::GoTo(image));
        }
    }

    pub fn toggle_matrix(&mut self) {
        let several = self.active().is_some_and(|c| c.viewport.frame_count() > 1);
        self.tools.matrix_on = several && !self.tools.matrix_on;
    }

    pub fn shows_matrix(&self) -> bool {
        self.tools.matrix_on
    }

    /// All images of the series in small, over everything. A click goes to one of them.
    pub(super) fn matrix(&mut self, ui: &Ui, cx: &ViewContext) {
        if !self.tools.matrix_on {
            self.tools.matrix = None;
            return;
        }
        let mut matrix = self.tools.matrix.take();
        let Some(content) = self.active() else {
            self.tools.matrix_on = false;
            return;
        };
        Navigator::follow(&mut matrix, content, cx.services.loader);
        let Some(mut shown) = matrix else {
            return;
        };
        let room = ui.ctx().content_rect().size() - vec2(80.0, 140.0);
        let color = look::of_study(cx.place);
        let id = ui.scope_id().with("matrix");
        let modal = egui::Modal::new(id).show(ui.ctx(), |ui| {
            let images = content.viewport.frame_count();
            ui.heading(format!("{images} images"));
            ui.colored_label(theme::DIM, content.row.description.as_str());
            ui.add_space(6.0);
            let clicked = shown.matrix(ui, content, room, color, cx.settings.shutter);
            ui.add_space(8.0);
            (clicked, ui.button("Close").clicked())
        });
        let (clicked, close) = modal.inner;
        let done = close || clicked.is_some() || modal.should_close();
        self.tools.matrix_on = !done;
        self.tools.matrix = Some(shown);
        if let Some(image) = clicked {
            self.apply(Command::GoTo(image));
        }
    }

    fn position_card(&mut self, ui: &mut Ui) {
        ui.set_width(250.0);
        let mut open = true;
        head(ui, "3D Position", &mut open);
        self.tools.position_on = open;
        let top = self.active().and_then(Content::over).map(|o| o.name());
        self.tools.moves_top &= top.is_some();
        if let Some(name) = top {
            ui.radio_value(&mut self.tools.moves_top, false, "The images");
            let words = widgets::line(
                ui,
                &format!("{name}, on top"),
                look::NOTE,
                look::Weight::Medium,
                look::INK,
                200.0,
            );
            ui.radio_value(&mut self.tools.moves_top, true, words.text().to_owned());
        }
        let on_top = self.tools.moves_top;
        let Some(content) = self.active_mut() else {
            return;
        };
        let Some(steps) = steps(content) else {
            ui.colored_label(DIM, "The place of these images is not known.");
            return;
        };
        let now = match content.over() {
            Some(over) if on_top => over.moved,
            _ => content.changes.moved.unwrap_or_default(),
        };
        let mut by = now;
        for (axis, (name, less, more)) in [
            (
                "X",
                "to the right of the patient",
                "to the left of the patient",
            ),
            ("Y", "to the front", "to the back"),
            ("Z", "to the feet", "to the head"),
        ]
        .into_iter()
        .enumerate()
        {
            ui.horizontal(|ui| {
                ui.label(name);
                let step = steps[axis];
                for (sign, text, way) in [(-1.0, "-", less), (1.0, "+", more)] {
                    let hint = format!("{name}{text}: {step:.2} mm {way}");
                    if word(ui, 30.0, text, &hint).clicked() {
                        by[axis] += sign * step;
                    }
                }
                let field = DragValue::new(&mut by[axis])
                    .speed(step / 4.0)
                    .range(-2000.0..=2000.0)
                    .fixed_decimals(2)
                    .suffix(" mm")
                    .update_while_editing(false);
                ui.add(field)
                    .on_hover_text(format!("{name} in the patient"));
            });
        }
        ui.horizontal(|ui| {
            if word(ui, 30.0, "Back to the file", "The place that the files say").clicked() {
                by = [0.0; 3];
            }
        });
        ui.colored_label(DIM, "Only in this view, for links, lines and fusion");
        if by != now {
            // Without the remains of many small steps.
            let by = by.map(|v| (v * 1000.0).round() / 1000.0);
            match content.over_mut() {
                Some(over) if on_top => over.moved = by,
                _ => content.move_to(by),
            }
        }
    }

    fn editor_card(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let Some(mut editor) = self.tools.editor.take() else {
            return;
        };
        ui.set_width(300.0);
        let mut open = true;
        head(ui, "Convolution Filter", &mut open);
        let kernel = &mut editor.kernel;
        ui.horizontal(|ui| {
            let name = TextEdit::singleline(&mut kernel.name)
                .hint_text("Name of the filter")
                .char_limit(40)
                .desired_width(170.0);
            ui.add(name);
            for (size, words) in [(3, "3 x 3"), (5, "5 x 5")] {
                if segment(ui, 30.0, words, kernel.size == size).clicked() && kernel.size != size {
                    *kernel = kernel.resized(size);
                }
            }
        });
        let size = kernel.size;
        egui::Grid::new("matrix")
            .spacing(vec2(4.0, 4.0))
            .show(ui, |ui| {
                for (i, v) in kernel.matrix.iter_mut().enumerate() {
                    let place = format!("Row {}, column {}", i / size + 1, i % size + 1);
                    let field = DragValue::new(v)
                        .range(-LARGEST_WEIGHT..=LARGEST_WEIGHT)
                        .speed(0.05);
                    ui.add_sized([52.0, 26.0], field).on_hover_text(place);
                    if (i + 1) % size == 0 {
                        ui.end_row();
                    }
                }
            });
        ui.horizontal(|ui| {
            ui.label("Normalization");
            let field = DragValue::new(&mut kernel.normalization).speed(0.05);
            ui.add(field)
                .on_hover_text("The sum is divided by this; 0 leaves it as it is");
            let sum = kernel.sum();
            if word(
                ui,
                30.0,
                &format!("Sum: {sum}"),
                "Take the sum of the matrix",
            )
            .clicked()
            {
                kernel.normalization = sum;
            }
        });
        let own = |all: &[Kernel], name: &str| all.iter().position(|k| k.name == name);
        let was = editor.was.as_deref();
        let is_own = was.and_then(|name| own(&cx.settings.filters, name));
        ui.horizontal(|ui| {
            if word(ui, 30.0, "Try", "On the images, without saving it").clicked() {
                match with_name(kernel).check() {
                    Ok(()) => editor.trouble = self.try_filter(with_name(kernel)),
                    Err(why) => editor.trouble = Some(why),
                }
            }
            if word(ui, 30.0, "Save", "Among the own filters, and on the images").clicked() {
                kernel.name = kernel.name.trim().to_owned();
                editor.trouble = kernel.check().err();
                if editor.trouble.is_none() {
                    match own(&cx.settings.filters, &kernel.name) {
                        Some(i) => cx.settings.filters[i] = kernel.clone(),
                        None => cx.settings.filters.push(kernel.clone()),
                    }
                    cx.requests.push(ViewRequest::SaveSettings);
                    editor.was = Some(kernel.name.clone());
                    self.try_filter(kernel.clone());
                }
            }
            ui.add_enabled_ui(is_own.is_some(), |ui| {
                if word(ui, 30.0, "Remove", "This own filter is deleted").clicked()
                    && let Some(i) = is_own
                {
                    cx.settings.filters.remove(i);
                    cx.requests.push(ViewRequest::SaveSettings);
                    editor.was = None;
                }
            });
        });
        if let Some(why) = editor.trouble {
            ui.colored_label(theme::WARN, why);
        }
        if open {
            self.tools.editor = Some(editor);
        }
    }

    /// For `--flow`: all of them at once.
    pub fn show_panels(&mut self, on: bool) {
        self.tools.navigator_on = on;
        self.tools.editor = None;
        self.show_position(on);
        if on {
            self.extra = Some(Panel::Filter);
            self.edit_filter(Some(Kernel::sharpen()));
        }
    }

    fn try_filter(&mut self, kernel: Kernel) -> Option<&'static str> {
        let one = self.active().is_some_and(Content::filters_one);
        self.choose_filter(Some(kernel), one);
        None
    }
}

fn with_name(kernel: &Kernel) -> Kernel {
    let mut kernel = kernel.clone();
    if kernel.name.trim().is_empty() {
        kernel.name = "Not saved".into();
    }
    kernel
}

impl Content {
    pub fn has_voi_lut(&self) -> bool {
        let shown = self.shown().map(|(_, f)| f.before.as_ref().unwrap_or(f));
        shown.is_some_and(|f| f.frame.voi_lut.is_some())
    }
}

fn shift_between(
    image: &LoadedFrame,
    mask: &LoadedFrame,
    cancel: &CancelToken,
) -> Result<[f64; 2], String> {
    let gray = |frame: &'_ LoadedFrame| match &frame.frame.pixels {
        Pixels::Gray(values) => Ok((
            [frame.frame.width, frame.frame.height].map(|n| n as usize),
            Arc::clone(values),
        )),
        Pixels::Rgba8(_) => Err("The images have colours.".to_owned()),
    };
    let ((size, a), (other, b)) = (gray(image)?, gray(mask)?);
    let image = viewer_engine::Gray { size, values: &a };
    let mask = viewer_engine::Gray {
        size: other,
        values: &b,
    };
    find_shift(image, mask, cancel).map_err(|e| e.to_string())
}

fn named(response: &Response, name: &str, value: f64) {
    let enabled = response.enabled();
    response.widget_info(|| WidgetInfo::slider(enabled, value, name));
    response.clone().on_hover_text(name);
}

/// A word that does something once.
pub(super) fn word(ui: &mut Ui, height: f32, words: &str, hint: &str) -> Response {
    let response = segment(ui, height, words, false);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, hint));
    widgets::tip(response, hint, "")
}

/// The name of a panel, and the button that closes it.
pub(super) fn head(ui: &mut Ui, name: &str, open: &mut bool) {
    ui.horizontal(|ui| {
        // The panel is moved with it, so its text can not be marked.
        ui.add(egui::Label::new(egui::RichText::new(name).strong()).selectable(false));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let hint = format!("Close {name}");
            if widgets::plain(ui, 26.0, Glyph::Close, false, &hint, "").clicked() {
                *open = false;
            }
        });
    });
}
