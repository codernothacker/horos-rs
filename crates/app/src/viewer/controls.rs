//! What floats above the images: who it is and the ways out of here at the top, the series at
//! the left, the tools at the bottom and what belongs to the tool above them. Where these are,
//! and what of the images they leave free.

use super::mouse::MouseTool;
use super::toolbar::DOCK;
use super::{Content, DraggedSeries, StudyView, Tile, ViewContext, ViewId, ViewRequest};
use crate::browser::series_thumbnail;
use crate::look::widgets::{self, plain, round, segment};
use crate::look::{self, DIM, Glyph, INK, SMALL, Size, WARN, Weight, text};
use crate::roi;
use crate::viewer::image_text;
use crate::{feature, overflow, toolbar};
use eframe::egui::{
    self, Align2, Area, Context, Id, Margin, Order, Popup, PopupCloseBehavior, Pos2, Rect, Role,
    ScrollArea, Sense, TextStyle, Ui, WidgetInfo, pos2, vec2,
};
use viewer_engine::{Command, WindowChoice, Zoom};
use viewer_library::display_name;

/// Below the images while the controls are hidden, for what always has to be there.
const STRIP: f32 = 26.0;
/// Of what gives way while the mouse draws on the image.
const FADED: f32 = 0.2;

/// What the pill above the tools is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Mouse(MouseTool),
    Slab,
    Fusion,
    Cine,
    Rois,
}

/// The parts of the window around the images.
#[derive(Clone, Copy, Debug)]
pub struct Stage {
    /// Where the controls are. With two studies side by side that is over both.
    pub all: Rect,
    /// This view has the tools.
    pub leads: bool,
    pub hidden: bool,
    pub series: bool,
    pub size: Size,
    /// Below the header is a line about the other study, or a warning.
    pub told: bool,
}

impl Stage {
    /// Which part of a view is free, and whether the images go below the controls. When there
    /// are many small images, they stay beside them.
    pub fn free(&self, view: Rect) -> Rect {
        if self.hidden {
            return view.with_max_y(view.bottom() - STRIP);
        }
        let (edge, control) = (self.size.edge(), self.size.control());
        let left = if self.series {
            self.all.left() + edge + self.size.thumbnail() + edge / 2.0
        } else {
            self.all.left() + edge
        };
        let told = if self.told {
            self.size.segments() + 6.0
        } else {
            0.0
        };
        let free = Rect::from_min_max(
            pos2(left, self.all.top() + edge + control + edge / 2.0 + told),
            pos2(self.all.right() - edge, self.dock_top() - edge / 2.0),
        );
        free.intersect(view)
    }

    fn dock_top(&self) -> f32 {
        self.all.bottom() - self.size.edge() - self.size.dock()
    }

    fn options_bottom(&self) -> f32 {
        self.dock_top() - 12.0
    }

    /// As [`Self::free`], and without the pill above the tools.
    pub fn beside_all(&self, view: Rect) -> Rect {
        let free = self.free(view);
        if self.hidden {
            return free;
        }
        let bottom = self.options_bottom() - self.size.segments() - 8.0;
        // The space between two views is there already.
        let left = if view.left() > self.all.left() + 1.0 {
            view.left()
        } else {
            free.left()
        };
        let right = if view.right() < self.all.right() - 1.0 {
            view.right()
        } else {
            free.right()
        };
        Rect::from_min_max(
            pos2(left, free.top()),
            pos2(right, free.bottom().min(bottom)),
        )
    }
}

/// The places of what floats, so that text on the images can go out of the way.
#[derive(Clone, Default)]
struct Taken(Vec<(u64, Rect)>);

fn taken_id(ctx: &Context) -> Id {
    Id::unique(("places of controls", ctx.viewport_id()))
}

fn take(ctx: &Context, rect: Rect) {
    let (now, id) = (ctx.cumulative_pass_nr(), taken_id(ctx));
    ctx.data_mut(|d| {
        let taken = d.get_temp_mut_or_default::<Taken>(id);
        taken.0.retain(|t| t.0 + 1 >= now);
        taken.0.push((now, rect));
    });
}

/// In this pass or the one before.
pub fn taken(ctx: &Context) -> Vec<Rect> {
    let (now, id) = (ctx.cumulative_pass_nr(), taken_id(ctx));
    let taken = ctx.data(|d| d.get_temp::<Taken>(id));
    let taken = taken.unwrap_or_default().0.into_iter();
    taken.filter(|t| t.0 + 1 >= now).map(|t| t.1).collect()
}

/// Something that floats, with its place from `at` by `pivot`.
struct Float {
    view: ViewId,
    name: &'static str,
    at: Pos2,
    pivot: Align2,
    faded: bool,
}

impl Float {
    fn show<R>(self, ui: &Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
        let ctx = ui.ctx();
        let area = Area::new(Id::unique(("floats", self.view, self.name)))
            .order(Order::Middle)
            .pivot(self.pivot)
            .fixed_pos(self.at)
            .constrain_to(ctx.content_rect())
            .info(toolbar::floating_info())
            .fade_in(false)
            .enabled(ui.is_enabled())
            .show(ctx, |ui| {
                if self.faded {
                    ui.set_opacity(FADED);
                }
                style(ui);
                content(ui)
            });
        take(ctx, area.response.rect);
        area.inner
    }
}

impl StudyView {
    fn float(&self, name: &'static str, at: Pos2, pivot: Align2) -> Float {
        Float {
            view: self.id,
            name,
            at,
            pivot,
            faded: false,
        }
    }

    /// Which tool the pill is about.
    pub(super) fn panel(&self, cx: &ViewContext) -> Panel {
        match self.extra {
            _ if self.rois.tool().is_some() => Panel::Rois,
            Some(panel) => panel,
            None => Panel::Mouse(cx.settings.mouse.left),
        }
    }

    pub(super) fn stage(&self, ui: &Ui, cx: &ViewContext) -> Stage {
        let own = ui.max_rect();
        let all = cx.stage.map_or(own, |s| s.with_min_y(own.top()));
        Stage {
            all,
            leads: cx.leads,
            hidden: cx.settings.controls_hidden,
            series: !cx.full_screen && !self.series.is_empty(),
            size: Size::of(all.size()),
            told: cx.pair.is_some() || self.is_noted(cx.settings),
        }
    }

    /// Everything that floats. After the images, so that it gets the mouse first.
    pub(super) fn controls(&mut self, ui: &mut Ui, stage: Stage, cx: &mut ViewContext) {
        let own = ui.max_rect();
        self.notes(ui, stage, cx);
        if stage.hidden {
            if stage.leads {
                self.show_again(ui, stage, cx);
            }
            self.pair_pill(ui, own, stage, cx);
            return;
        }
        let at_left = own.left() <= stage.all.left() + 1.0;
        if at_left {
            self.patient(ui, stage, cx);
        }
        if stage.leads {
            self.ways(ui, stage, cx);
            if stage.series {
                self.thumbnails(ui, stage, cx);
            }
            self.dock(ui, stage, cx);
            self.options(ui, stage, cx);
        }
        self.pair_pill(ui, own, stage, cx);
    }

    /// What has to be visible in every window.
    fn notes(&self, ui: &Ui, stage: Stage, cx: &ViewContext) {
        let own = ui.max_rect();
        // Of two studies side by side the left one says it.
        if own.left() > stage.all.left() + 1.0 {
            return;
        }
        let edge = stage.size.edge();
        let low = if stage.hidden { 4.0 } else { edge - 4.0 };
        let mut at = pos2(stage.all.left() + edge, stage.all.bottom() - low);
        for (i, (note, why)) in cx.notes.iter().enumerate() {
            let rect = image_text(ui.painter(), at, Align2::LEFT_BOTTOM, note, SMALL, WARN);
            let id = ui.scope_id().with(("note", i));
            let label = ui.interact(rect, id, Sense::hover());
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, note));
            if !why.is_empty() {
                label.on_hover_text(why);
            }
            take(ui.ctx(), rect.expand(2.0));
            if stage.hidden {
                at.x = rect.right() + 16.0;
            } else {
                at.y = rect.top() - 2.0;
            }
        }
    }

    fn show_again(&self, ui: &mut Ui, stage: Stage, cx: &mut ViewContext) {
        let place = Rect::from_min_max(
            stage.all.right_bottom() - vec2(170.0, STRIP - 2.0),
            stage.all.right_bottom() - vec2(8.0, 2.0),
        );
        let words = egui::RichText::new("Show controls (J)").font(text(SMALL, Weight::Medium));
        let button = egui::Button::new(words.color(DIM)).frame(false);
        if ui.put(place, button).clicked() {
            cx.settings.controls_hidden = false;
        }
    }

    /// Who it is, above the images of the study at the left edge.
    fn patient(&self, ui: &Ui, stage: Stage, cx: &mut ViewContext) {
        let edge = stage.size.edge();
        let at = stage.all.left_top() + vec2(edge, edge);
        let float = self.float("patient", at, Align2::LEFT_TOP);
        let (name, about) = self.identity(cx.settings.hide_identity);
        let height = stage.size.control();
        // The search stays in the middle.
        let most = (stage.all.width() * 0.36).max(180.0);
        float.show(ui, |ui| {
            let (large, small) = match stage.size {
                Size::Usual => (look::LARGE, SMALL),
                Size::Small => (look::NOTE, 12.0),
            };
            let room = most - height - 16.0;
            let name = widgets::line(ui, &name, large, Weight::Semi, INK, room);
            let about = widgets::line(ui, &about, small, Weight::Medium, DIM, room);
            let width = name.size().x.max(about.size().x);
            let size = vec2(height * 0.9 + width + height * 0.4, height);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let spoken = format!("{}, {}", name.text(), about.text());
            response.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("Database: {spoken}"))
            });
            look::float(ui.painter(), rect, height / 2.0);
            if response.hovered() {
                ui.painter()
                    .rect_filled(rect, look::radius(height / 2.0), look::hovered());
            }
            let left = rect.left() + height * 0.9;
            let back = pos2(rect.left() + height * 0.5, rect.center().y);
            Glyph::Back.paint(ui.painter(), back, 20.0, INK);
            let top = rect.center().y - (name.size().y + about.size().y) / 2.0;
            let below = top + name.size().y;
            ui.painter().galley(pos2(left, top), name, INK);
            ui.painter().galley(pos2(left, below), about, DIM);
            let response = widgets::tip(response, "Back to the list of studies", "Ctrl D");
            if response.clicked() {
                cx.requests.push(ViewRequest::Database);
            }
        });
    }

    /// The name, and the ID with the birth date and sex.
    pub(super) fn identity(&self, hidden: bool) -> (String, String) {
        let Some(row) = &self.row else {
            return ("Study".into(), String::new());
        };
        if hidden {
            return ("Name hidden".into(), look::day(&row.study_date));
        }
        let name = display_name(&row.patient_name);
        let name = match name.trim() {
            "" => "No name".to_owned(),
            name => name.to_owned(),
        };
        let parts = [
            row.patient_id.trim().to_owned(),
            look::day(&row.patient_birth_date),
            row.patient_sex.trim().to_owned(),
        ];
        let parts: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        (name, parts.join(", "))
    }

    /// The search in the middle, and links, layout and report at the right.
    fn ways(&mut self, ui: &Ui, stage: Stage, cx: &mut ViewContext) {
        let (edge, size) = (stage.size.edge(), stage.size);
        let search = (stage.all.width() * 0.27).clamp(0.0, 420.0);
        let at = pos2(stage.all.center().x, stage.all.top() + edge);
        let words = "Find a tool, study or setting";
        let clicked = self.float("search", at, Align2::CENTER_TOP).show(ui, |ui| {
            if search >= 200.0 {
                widgets::search_pill(ui, size, search, words).clicked()
            } else {
                round(ui, size, Glyph::Find, false, words, "Ctrl K").clicked()
            }
        });
        if clicked {
            cx.requests.push(ViewRequest::Search);
        }
        let at = stage.all.right_top() + vec2(-edge, edge);
        self.float("ways", at, Align2::RIGHT_TOP).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = look::GAP;
                ui.spacing_mut().interact_size.y = size.control();
                self.link_menu(ui, cx);
                self.layout_menu(ui, cx);
                let report = widgets::main_button(ui, size, "Write report");
                if report.clicked() {
                    let command = feature::Command::Reports(self.study);
                    let request = feature::Request::To(feature::Kind::Report, command);
                    cx.services.ask(request);
                }
            });
        });
    }

    /// The series of the study, those on the screen with a frame in its colour.
    fn thumbnails(&mut self, ui: &Ui, stage: Stage, cx: &mut ViewContext) {
        const SPACE: f32 = 12.0;
        let (edge, side) = (stage.size.edge(), stage.size.thumbnail());
        let count = self.series.len() as f32;
        let whole = count * (side + SPACE) - SPACE;
        let room = stage.free(stage.all).y_range().shrink(6.0);
        let height = whole.min(room.span()).max(side);
        let top = room.center() - height / 2.0;
        let at = pos2(stage.all.left() + edge - 4.0, top - 4.0);
        let mut float = self.float("series", at, Align2::LEFT_TOP);
        float.faded = self.draws(ui);
        let color = look::of_study(cx.place);
        let mut open = None;
        float.show(ui, |ui| {
            ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
            ui.set_width(side + 8.0);
            let list = ScrollArea::vertical()
                .max_height(height + 8.0)
                .min_scrolled_height(height + 8.0)
                .auto_shrink(false);
            list.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = SPACE;
                for s in &self.series {
                    let is_it = |t: &Tile| t.series() == Some(s.id);
                    let frame = match () {
                        _ if self.tiles.get(self.active).is_some_and(is_it) => Some(color),
                        _ if self.tiles.iter().any(is_it) => Some(color.gamma_multiply(0.55)),
                        _ => None,
                    };
                    let row = ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        series_thumbnail(ui, s, side, frame, cx.thumbnails)
                    });
                    let response = row.inner;
                    if roi::is_roi_series(s) {
                        response.on_hover_text("ROIs of this study. They are shown on its images.");
                        continue;
                    }
                    if s.frame_count == 0 {
                        continue;
                    }
                    response.context_menu(|ui| {
                        feature::series_entries(ui, cx.services, std::slice::from_ref(s));
                    });
                    response.dnd_set_drag_payload(DraggedSeries(self.id, s.id));
                    if response.clicked() {
                        open = Some(s.id);
                    }
                }
            });
        });
        if let Some(id) = open {
            self.show_series(self.active, id, cx.services);
        }
    }

    /// The mouse works on an image now, and what floats gives way.
    fn draws(&self, ui: &Ui) -> bool {
        self.dragging && ui.input(|i| i.pointer.any_down() && i.pointer.is_decidedly_dragging())
    }

    fn dock(&mut self, ui: &Ui, stage: Stage, cx: &mut ViewContext) {
        let size = stage.size;
        let at = stage.all.center_bottom() - vec2(0.0, size.edge());
        let panel = self.panel(cx);
        let entries = self.dock_entries(panel);
        let mut look = std::mem::take(&mut cx.settings.dock);
        let (tools, changed) = toolbar::items(ui.ctx(), DOCK, &mut look, &entries);
        cx.settings.dock = look;
        if changed {
            cx.requests.push(ViewRequest::SaveSettings);
        }
        // At both sides there is room for text in the corners.
        let room = stage.all.width() - 2.0 * (size.edge() + 150.0);
        let step = size.control() + 4.0;
        let fits = ((room - 20.0 - 2.0 * step - 70.0) / step).max(1.0) as usize;
        let tools = toolbar::most_wanted(tools, fits);
        self.float("dock", at, Align2::CENTER_BOTTOM)
            .show(ui, |ui| {
                widgets::dock(ui, size, |ui| {
                    for item in tools {
                        self.dock_item(ui, size, item, cx);
                    }
                    let more = plain(ui, size.control(), Glyph::More, false, overflow::MORE, "");
                    Popup::menu(&more)
                        // Several things can be set, and a number typed.
                        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            ui.set_max_height((stage.all.height() - 140.0).max(160.0));
                            ScrollArea::vertical().show(ui, |ui| self.all_tools(ui, cx));
                        });
                });
            });
    }

    /// What belongs to the tool that is used.
    fn options(&mut self, ui: &Ui, stage: Stage, cx: &mut ViewContext) {
        let size = stage.size;
        let height = size.segments();
        let panel = self.panel(cx);
        let at = pos2(stage.all.center().x, stage.options_bottom());
        let mut float = self.float("options", at, Align2::CENTER_BOTTOM);
        float.faded = self.draws(ui);
        let widest = stage.all.width() - 2.0 * size.edge();
        float.show(ui, |ui| {
            if panel == Panel::Rois {
                ui.set_max_width(widest.min(880.0));
                let changed = widgets::card(ui, |ui| self.rois.bar(ui, &mut cx.settings.rois));
                if changed.inner {
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                return;
            }
            let margin = Margin::symmetric(if panel_is_text(panel) { 14 } else { 4 }, 4);
            widgets::floating(ui, height / 2.0, margin, |ui| {
                ui.set_height(height - 8.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.add_enabled_ui(self.active().is_some(), |ui| match panel {
                    Panel::Mouse(MouseTool::Window) => {
                        ui.horizontal(|ui| self.contrast(ui, widest, height - 8.0));
                    }
                    Panel::Mouse(tool) => {
                        ui.horizontal(|ui| self.place_options(ui, tool, height - 8.0, cx));
                    }
                    Panel::Slab => self.slab_group(ui),
                    Panel::Fusion => self.fusion_group(ui, cx),
                    Panel::Cine => {
                        ui.horizontal(|ui| self.cine_group(ui, height - 8.0, cx));
                    }
                    Panel::Rois => {}
                });
            });
        });
    }

    /// The usual windows by name, the values, and all others with the colours in menus.
    fn contrast(&mut self, ui: &mut Ui, room: f32, height: f32) {
        let (usual, _) = self.presets();
        let state = self.active().map(|c| c.viewport.state().window);
        let now = self.active().and_then(|c| c.viewport.windowing());
        let now = now.map(|w| w.window);
        let mut chosen = None;
        let file = matches!(state, Some(WindowChoice::Default | WindowChoice::PerFrame));
        if segment(ui, height, "Default", file).clicked() {
            chosen = Some(Command::SetWindow(WindowChoice::Default));
        }
        let most = if room < 900.0 { 2 } else { 4 };
        for p in usual.iter().take(most) {
            let on = !file && Some(p.window()) == now;
            if segment(ui, height, &p.name, on).clicked() {
                chosen = Some(Command::SetWindowValues(p.window()));
            }
        }
        if let Some(command) = chosen {
            self.apply(command);
        }
        ui.add_space(6.0);
        self.window_fields(ui);
        ui.add_space(4.0);
        drop_down(ui, height, Glyph::Down, "WL/WW", |ui| {
            self.window_entries(ui)
        });
        drop_down(ui, height, Glyph::Layers, "CLUT", |ui| {
            self.colour_entries(ui)
        });
    }

    /// For the tools that move the image or go to another one.
    fn place_options(&mut self, ui: &mut Ui, tool: MouseTool, height: f32, cx: &mut ViewContext) {
        use std::f64::consts::FRAC_PI_2;
        let commands: &[(&str, &str, Command)] = match tool {
            MouseTool::Scroll => {
                self.image_number(ui);
                self.play_button(ui, height, cx);
                return;
            }
            MouseTool::Rotate => &[
                ("90\u{b0}", "Rotate clockwise", Command::Rotate(FRAC_PI_2)),
                ("Flip", "Flip left to right (H)", Command::FlipHorizontal),
                (
                    "Upside down",
                    "Flip top to bottom (V)",
                    Command::FlipVertical,
                ),
                ("Reset", "Reset (R)", Command::Reset),
            ],
            _ => &[
                ("Fit", "Fit (F)", Command::SetZoom(Zoom::Fit)),
                (
                    "Actual size",
                    "One screen pixel per image pixel",
                    Command::SetZoom(Zoom::Scale(1.0)),
                ),
                ("Reset", "Reset (R)", Command::Reset),
            ],
        };
        let mut chosen = None;
        for (word, hint, command) in commands {
            if word_button(ui, height, word, hint).clicked() {
                chosen = Some(command.clone());
            }
        }
        if let Some(command) = chosen {
            self.apply(command);
        }
    }

    /// To type or to drag.
    fn image_number(&mut self, ui: &mut Ui) {
        let Some(content) = self.active() else {
            return;
        };
        let count = content.viewport.frame_count();
        let now = content.viewport.state().frame + 1;
        let mut number = now;
        ui.add_space(4.0);
        ui.label("Image");
        let field = egui::DragValue::new(&mut number)
            .range(1..=count.max(1))
            .speed(0.1)
            .update_while_editing(false);
        ui.add(field).on_hover_text("Image number");
        ui.label(format!("of {count}"));
        ui.add_space(6.0);
        if number != now {
            self.apply(Command::GoTo(number - 1));
        }
    }

    fn cine_group(&mut self, ui: &mut Ui, height: f32, cx: &mut ViewContext) {
        self.play_button(ui, height, cx);
        ui.add_space(6.0);
        let ready = |c: &Content| c.viewport.frame_count() > 1 && c.speed_known();
        let several = self.active().is_some_and(ready);
        ui.add_enabled_ui(several, |ui| self.rate(ui, cx));
        ui.add_space(8.0);
    }

    fn play_button(&mut self, ui: &mut Ui, height: f32, cx: &mut ViewContext) {
        let several = self.active().is_some_and(|c| c.viewport.frame_count() > 1);
        let on = self.active().is_some_and(Content::playing);
        let (glyph, hint) = if on {
            (Glyph::Stop, "Stop (space bar)")
        } else {
            (Glyph::Play, "Play (space bar)")
        };
        ui.add_enabled_ui(several, |ui| {
            if plain(ui, height, glyph, on, hint, "").clicked() {
                self.toggle_cine(ui.ctx(), cx.settings.cine_rate);
            }
        });
    }

    /// What the two studies have to do with each other, and what is not as it should be.
    fn pair_pill(&mut self, ui: &Ui, own: Rect, stage: Stage, cx: &mut ViewContext) {
        let noted = self.is_noted(cx.settings);
        if cx.pair.is_none() && !noted {
            return;
        }
        // Hidden controls leave the images free, but not without the warnings.
        let float = if stage.hidden {
            let at = own.center_bottom() - vec2(0.0, 3.0);
            self.float("pair", at, Align2::CENTER_BOTTOM)
        } else {
            let top = stage.all.top() + stage.size.edge() + stage.size.control() + 8.0;
            let at = pos2(own.center().x, top);
            let mut float = self.float("pair", at, Align2::CENTER_TOP);
            float.faded = self.draws(ui);
            float
        };
        let height = stage.size.segments();
        float.show(ui, |ui| {
            if stage.hidden {
                let row = |ui: &mut Ui| {
                    self.warnings(ui, cx);
                    self.pair_row(ui, true, cx);
                };
                ui.horizontal(row);
                return;
            }
            ui.set_max_width(own.width() - 24.0);
            widgets::floating(ui, height / 2.0, Margin::symmetric(14, 4), |ui| {
                ui.set_min_height(height - 8.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                self.warnings(ui, cx);
                self.pair_row(ui, false, cx);
            });
        });
    }
}

fn panel_is_text(panel: Panel) -> bool {
    matches!(panel, Panel::Slab | Panel::Fusion)
}

/// A word that does something once.
fn word_button(ui: &mut Ui, height: f32, word: &str, hint: &str) -> egui::Response {
    let response = segment(ui, height, word, false);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, hint));
    widgets::tip(response, hint, "")
}

fn drop_down(ui: &mut Ui, height: f32, glyph: Glyph, name: &str, content: impl FnOnce(&mut Ui)) {
    let button = plain(ui, height, glyph, false, name, "");
    Popup::menu(&button).show(|ui| {
        let height = ui.ctx().content_rect().height() * 0.7;
        ScrollArea::vertical().max_height(height).show(ui, content);
    });
}

fn style(ui: &mut Ui) {
    let style = ui.style_mut();
    for name in [TextStyle::Body, TextStyle::Button] {
        style
            .text_styles
            .insert(name, text(look::NOTE, Weight::Medium));
    }
    let widgets = &mut style.visuals.widgets;
    for w in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        w.corner_radius = look::radius(12.0);
    }
    for (w, fill) in [
        (&mut widgets.inactive, look::hovered()),
        (&mut widgets.hovered, look::chosen()),
        (&mut widgets.open, look::chosen()),
    ] {
        (w.bg_fill, w.weak_bg_fill) = (fill, fill);
        w.bg_stroke = egui::Stroke::NONE;
    }
}
