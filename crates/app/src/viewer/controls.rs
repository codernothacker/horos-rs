//! What floats above the images: who it is and the ways out of here at the top, the series at
//! the left, the tools at the bottom and what belongs to the tool above them. Where these are,
//! and what of the images they leave free.

use super::mouse::MouseTool;
use super::settings::{Annotations, Settings};
use super::toolbar::{DOCK, InDock};
use super::true_size::PIXEL_BY_PIXEL;
use super::{Content, DraggedSeries, StudyView, Tile, ViewContext, ViewId, ViewRequest};
use crate::browser::{Card, series_thumbnail};
use crate::keys;
use crate::look::widgets::{self, plain, round, segment};
use crate::look::{self, DIM, Glyph, INK, SMALL, Size, Weight, text};
use crate::roi;
use crate::toolbar::floating::{notes_height, show_notes};
use crate::{documents, feature, overflow, toolbar};
use eframe::egui::{
    self, Align2, Area, Color32, Context, Id, Margin, Order, Popup, PopupCloseBehavior, Pos2, Rect,
    Role, ScrollArea, Sense, Stroke, TextStyle, Ui, WidgetInfo, pos2, vec2,
};
use viewer_engine::{Command, WindowChoice, Zoom, person_name};

/// Below the images while the controls are hidden, for what always has to be there.
const STRIP: f32 = 26.0;
/// Of what gives way while the mouse draws on the image.
const FADED: f32 = 0.2;

/// Room for the warnings of each of two studies.
const NOTED: f32 = 44.0;

/// What the pill above the tools is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Mouse(MouseTool),
    Slab,
    Fusion,
    Cine,
    Phases,
    Filter,
    Subtract,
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
    /// How high that was the last time. In a small window it takes several lines.
    pub told_height: f32,
    /// How high the notes are below the dock, when there is no room beside it.
    pub noted: f32,
    /// There is one image, and nothing beside it.
    pub one: bool,
    /// The pill above the dock is there.
    pub options: bool,
    /// How high the strip with the small images is, above that pill.
    pub strip: f32,
    /// How high the pill or the card above the dock is.
    pub card: f32,
    /// How wide the panels at the right edge are.
    pub aside: f32,
}

impl Stage {
    /// Which part of a view is free, and whether the images go below the controls. When there
    /// are many small images, they stay beside them.
    pub fn free(&self, view: Rect) -> Rect {
        self.beside_panels(self.for_panels(view))
    }

    /// The images and their texts stay beside the panels at the right.
    pub fn beside_panels(&self, view: Rect) -> Rect {
        let right = self.all.right() - if self.hidden { 0.0 } else { self.aside };
        view.with_max_x(view.right().min(right).max(view.left()))
    }

    /// The same without what the panels at the right take.
    pub fn for_panels(&self, view: Rect) -> Rect {
        if self.hidden {
            let top = view.top().max(self.all.top());
            return view.with_min_y(top).with_max_y(view.bottom() - STRIP);
        }
        let (edge, control) = (self.size.edge(), self.size.control());
        let left = if self.series {
            self.all.left() + edge + self.size.thumbnail() + edge / 2.0
        } else {
            self.all.left() + edge
        };
        let told = if self.told {
            self.told_height + 6.0
        } else {
            0.0
        };
        let free = Rect::from_min_max(
            pos2(left, self.all.top() + edge + control + edge / 2.0 + told),
            pos2(self.all.right(), self.bottom_of_images()),
        );
        free.intersect(view)
    }

    /// The same for a high panel, that must not reach the options of the tools above the dock.
    pub(super) fn for_cards(&self, view: Rect) -> Rect {
        let free = self.for_panels(view);
        if self.hidden {
            return free;
        }
        let options = self.options_bottom() - self.card - 6.0;
        free.with_max_y(free.bottom().min(options))
    }

    /// The strip has its place above that of the pill, which comes and goes.
    fn bottom_of_images(&self) -> f32 {
        if self.strip > 0.0 {
            self.options_bottom() - self.card - 6.0 - self.strip
        } else {
            self.dock_top() - self.size.edge() / 2.0
        }
    }

    /// One image alone goes up beside the controls at the top when none of them is over it.
    /// `ratio` is its width for a height of 1, and `free` what lies below them.
    pub(super) fn beside_header(&self, free: Rect, ratio: f32, taken: &[Rect]) -> Rect {
        let top = self.all.top() + self.size.edge() / 2.0;
        let header = self.all.top() + self.size.edge() + self.size.control() + 4.0;
        let mut above = taken.iter().filter(|r| r.bottom() <= header).peekable();
        // Before the first picture nobody knows how wide they are.
        if self.hidden || !self.one || self.told || above.peek().is_none() || top >= free.top() {
            return free;
        }
        let high = free.with_min_y(top);
        let half = (high.height() * ratio).min(high.width()) / 2.0 + look::GAP;
        let column = Rect::from_x_y_ranges(
            high.center().x - half..=high.center().x + half,
            top..=free.top(),
        );
        match above.any(|r| r.intersects(column)) {
            true => free,
            false => high,
        }
    }

    fn is_narrow(&self) -> bool {
        self.all.width() < 600.0
    }

    /// Below the dock. In a narrow window there is no room beside it for the notes.
    fn dock_edge(&self) -> f32 {
        self.size.edge() + self.noted
    }

    fn dock_top(&self) -> f32 {
        self.all.bottom() - self.dock_edge() - self.size.dock()
    }

    fn options_bottom(&self) -> f32 {
        self.dock_top() - 12.0
    }

    /// Where the lowest text of the images ends, for all in one row at the same height.
    pub fn text_line(&self, view: Rect) -> f32 {
        match () {
            _ if self.hidden => f32::INFINITY,
            _ if self.strip > 0.0 => self.bottom_of_images() - 4.0,
            // In the corners of the window, beside the dock.
            _ if self.one => view.bottom() - self.size.edge() + 4.0,
            _ if self.options => self.options_bottom() - self.size.segments() - 10.0,
            _ => self.dock_top() - 14.0,
        }
    }

    /// Where the mouse has to be for the pill above the dock.
    fn near_dock(&self, shown: bool, panel: Panel) -> Rect {
        let above = match panel {
            _ if !shown => 24.0,
            Panel::Rois | Panel::Subtract => self.card + 30.0,
            _ => self.size.segments() + 40.0,
        };
        let half = (self.all.width() / 2.0).min(480.0);
        let center = self.all.center().x;
        Rect::from_min_max(
            pos2(center - half, self.dock_top() - above),
            pos2(center + half, self.all.bottom()),
        )
    }
}

/// Whether the pill above the dock is there. With several images it comes when the mouse goes
/// to the dock, and for some seconds after another tool was chosen.
#[derive(Clone, Copy, Default)]
struct Options {
    pass: u64,
    shown: bool,
    until: f64,
}

/// Seconds.
const AFTER_CHOICE: f64 = 4.0;

fn options_id(ctx: &Context) -> Id {
    Id::unique(("options above the dock", ctx.viewport_id()))
}

/// Where the dock is.
fn dock_id(ctx: &Context) -> Id {
    Id::unique(("place of the dock", ctx.viewport_id()))
}

/// The places of what floats, so that text on the images can go out of the way.
#[derive(Clone, Default)]
struct Taken(Vec<(u64, Rect)>);

fn taken_id(ctx: &Context) -> Id {
    Id::unique(("places of controls", ctx.viewport_id()))
}

/// Nothing on the images may be here.
pub fn take(ctx: &Context, rect: Rect) {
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
pub(super) struct Float {
    view: ViewId,
    name: &'static str,
    at: Pos2,
    pivot: Align2,
    faded: bool,
}

impl Float {
    pub(super) fn show<R>(self, ui: &Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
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
    pub(super) fn float(&self, name: &'static str, at: Pos2, pivot: Align2) -> Float {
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
            // Another series may have none.
            Some(Panel::Phases) if !self.has_phases() => Panel::Mouse(cx.settings.mouse.left),
            Some(panel) => panel,
            None => Panel::Mouse(cx.settings.mouse.left),
        }
    }

    pub(super) fn stage(&self, ui: &Ui, cx: &ViewContext) -> Stage {
        let own = ui.max_rect();
        // The tabs above can have different heights, and the images begin at the same one.
        let partner = cx.pair.as_ref().map(|p| p.view);
        let top = partner.map_or(own.top(), |v| v.own.top().max(own.top()));
        let all = cx.stage.map_or(own, |s| s.with_min_y(top));
        let one = cx.pair.is_none() && (self.enlarged.is_some() || self.tiles.len() == 1);
        // Each has its own warnings, in a line below what is said about both.
        let beside = cx.stage.is_some() && partner.is_some();
        let noted = self.is_noted(cx.settings) || partner.is_some_and(|v| v.is_noted(cx.settings));
        let mut stage = Stage {
            all,
            leads: cx.leads,
            hidden: cx.settings.controls_hidden,
            series: !cx.full_screen && !self.series.is_empty(),
            size: Size::of(all.size()),
            told: cx.pair.is_some() || self.is_noted(cx.settings),
            told_height: self
                .told_height
                .max(partner.map_or(0.0, |v| v.told_height))
                .max(Size::of(all.size()).segments())
                + if beside && noted { NOTED } else { 0.0 },
            noted: 0.0,
            one,
            options: false,
            strip: self.navigator_height(),
            card: 0.0,
            aside: self
                .panels_width()
                .max(partner.map_or(0.0, |v| v.panels_width())),
        };
        stage.card = match self.panel(cx) {
            Panel::Rois | Panel::Subtract => self.tools.card.max(stage.size.segments()),
            _ => stage.size.segments(),
        };
        if stage.is_narrow() {
            let wide = all.width() - 2.0 * stage.size.edge();
            stage.noted = notes_height(ui, &cx.notes, wide, true) + 2.0;
        }
        // The image goes on below them.
        stage.options = self.options_shown(ui.ctx(), &stage, cx);
        stage
    }

    fn options_shown(&self, ctx: &Context, stage: &Stage, cx: &ViewContext) -> bool {
        let (id, pass) = (options_id(ctx), ctx.cumulative_pass_nr());
        let mut options = ctx.data(|d| d.get_temp::<Options>(id)).unwrap_or_default();
        // Two studies side by side have it together.
        if options.pass == pass {
            return options.shown;
        }
        let near = stage.near_dock(options.shown, self.panel(cx));
        let (pointer, down, now) =
            ctx.input(|i| (i.pointer.latest_pos(), i.pointer.any_down(), i.time));
        // Nothing moves while the mouse draws, a menu is open or a value is typed.
        let used =
            options.shown && (egui::Popup::is_any_open(ctx) || ctx.egui_wants_keyboard_input());
        // Several clicks make an angle or a polygon, and it may lie there.
        let draws = self.rois.is_drawing();
        if draws {
            options.shown = false;
        } else if self.rois.is_to_be_written() {
            options.shown = true;
        } else if !down && !used {
            options.shown = pointer.is_some_and(|p| near.contains(p)) || now < options.until;
        }
        if now < options.until {
            let rest = std::time::Duration::from_secs_f64(options.until - now);
            ctx.request_repaint_after(rest);
        }
        options.pass = pass;
        ctx.data_mut(|d| d.insert_temp(id, options));
        options.shown
    }

    /// Another tool was chosen, perhaps with a key.
    fn note_choice(&mut self, ctx: &Context, cx: &ViewContext) {
        let panel = Some(self.panel(cx));
        let before = std::mem::replace(&mut self.last_panel, panel);
        if before.is_some() && before != panel {
            let (id, now) = (options_id(ctx), ctx.input(|i| i.time));
            ctx.data_mut(|d| {
                let options = d.get_temp_mut_or_default::<Options>(id);
                options.shown = true;
                options.until = now + AFTER_CHOICE;
            });
            ctx.request_repaint();
        }
    }

    /// Everything that floats. After the images, so that it gets the mouse first.
    pub(super) fn controls(&mut self, ui: &mut Ui, stage: Stage, cx: &mut ViewContext) {
        let own = ui.max_rect();
        if stage.hidden {
            self.notes(ui, stage, cx);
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
            if stage.options {
                self.options(ui, stage, cx);
            }
            self.note_choice(ui.ctx(), cx);
            self.scout_card(ui, own, stage, cx);
            self.panels(ui, stage, cx);
        }
        // When it is known where the dock is.
        self.notes(ui, stage, cx);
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
        let mut wide = stage.all.width() - 2.0 * edge;
        if stage.hidden {
            wide -= 170.0;
        } else if !stage.is_narrow() {
            let area = Id::unique(("floats", self.id, "options"));
            let open = ui.memory(|m| m.area_rect(area));
            let open = open.filter(|_| stage.options);
            // Not inside of `data`: it would ask the context while that is locked, and wait for
            // ever when a thread asks for a new frame at this moment.
            let id = dock_id(ui.ctx());
            let dock = ui.data(|d| d.get_temp::<Rect>(id));
            // Beside the dock they stay below what is open above it.
            let low = |beside: &f32| {
                let top = at.y - notes_height(ui, &cx.notes, *beside, false);
                *beside >= 100.0 && open.is_none_or(|o| top > o.bottom() + 4.0)
            };
            match dock.map(|d| d.left() - at.x - 10.0).filter(low) {
                Some(beside) => wide = beside,
                None => {
                    let top = open.map_or(stage.dock_top(), |o| o.top().min(stage.dock_top()));
                    at.y = top - 6.0;
                }
            }
        }
        let id = ui.scope_id().with("notes");
        show_notes(
            ui,
            id,
            &cx.notes,
            (at, wide),
            stage.hidden || stage.is_narrow(),
        );
    }

    fn show_again(&self, ui: &mut Ui, stage: Stage, cx: &mut ViewContext) {
        let place = Rect::from_min_max(
            stage.all.right_bottom() - vec2(170.0, STRIP - 2.0),
            stage.all.right_bottom() - vec2(8.0, 2.0),
        );
        let words =
            egui::RichText::new(keys::told("Show controls (J)")).font(text(SMALL, Weight::Medium));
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
        let who = self.identity(cx.settings.hide_identity);
        let spoken = format!("{}, {}", who.0, who.1);
        let (name, about) = self.said_above(who, cx.settings);
        let height = stage.size.control();
        // The buttons at the right keep their place.
        let buttons = 4.0 * (height + look::GAP) + if stage.is_narrow() { 0.0 } else { 80.0 };
        let room = stage.all.width() - 2.0 * edge - buttons;
        let most = (stage.all.width() * 0.36).max(180.0).min(room);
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
            response.widget_info(|| {
                let name = "Database: the list of studies";
                let mut info = WidgetInfo::labeled(Role::Button, true, name);
                info.current_text_value = Some(spoken.clone());
                info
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

    /// What the study is, when the image that is used says whose it is already.
    fn said_above(&self, who: (String, String), settings: &Settings) -> (String, String) {
        let level = matches!(settings.level(), Annotations::Full | Annotations::Simple);
        // Long names have several lines.
        let plain = |s: &str| s.split_whitespace().collect::<String>();
        let written = self.active().and_then(|c| c.cells().first());
        let written = written.map_or(String::new(), |c| {
            c.written.iter().map(|w| plain(&w.0)).collect()
        });
        let name = self
            .row
            .as_ref()
            .map(|r| plain(&person_name(&r.patient_name)));
        let said = name.is_some_and(|n| !n.is_empty() && written.contains(&n));
        let row = self.row.as_ref().filter(|r| r.merged_count == 0);
        let Some(row) = row.filter(|_| level && said) else {
            return who;
        };
        let name = match row.description.trim() {
            "" => "Study".to_owned(),
            name => name.to_owned(),
        };
        let series = row.series_count;
        let images = crate::browser::words::count(row.frame_count.into(), "image", "images");
        (name, format!("{series} series, {images}"))
    }

    /// The name, and the ID with the birth date and sex.
    pub(super) fn identity(&self, hidden: bool) -> (String, String) {
        let Some(row) = &self.row else {
            return ("Study".into(), String::new());
        };
        if hidden {
            return ("Name hidden".into(), look::day(&row.study_date));
        }
        // Of merged studies the one of the image that is active.
        let active = self.active().map(|c| &c.row);
        let from = active.and_then(|r| r.merged_from.as_deref());
        if row.merged_patients && active.is_some_and(|r| super::marked::Marked::of(r.id).is_some())
        {
            let about = "Each image says whose it is";
            return ("Several patients".into(), about.into());
        }
        let row = from.map_or(row, |f| &f.study);
        // The family name first, as on the images of other programs.
        let name = person_name(&row.patient_name);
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
        // In smaller windows it would take the best place of the image.
        let wide = if stage.one { 2200.0 } else { 1400.0 };
        let search = if stage.all.width() < wide { 0.0 } else { 420.0 };
        let words = "Find a tool, study or setting";
        let mut wanted = false;
        if search > 0.0 {
            let at = pos2(stage.all.center().x, stage.all.top() + edge);
            let float = self.float("search", at, Align2::CENTER_TOP);
            let pill = |ui: &mut Ui| {
                let pill = widgets::search_pill(ui, size, search, words);
                crate::guide::seen(ui, DOCK, "search", pill.rect);
                pill.clicked()
            };
            wanted = float.show(ui, pill);
        }
        let at = stage.all.right_top() + vec2(-edge, edge);
        self.float("ways", at, Align2::RIGHT_TOP).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = look::GAP;
                ui.spacing_mut().interact_size.y = size.control();
                if search <= 0.0 {
                    let find = round(ui, size, Glyph::Find, false, words, &keys::for_search());
                    crate::guide::seen(ui, DOCK, "search", find.rect);
                    wanted = find.clicked();
                }
                self.link_menu(ui, cx);
                crate::guide::around(ui, DOCK, "windows", |ui| self.layout_menu(ui, cx));
                let name = "Write report";
                let report = if stage.is_narrow() {
                    round(ui, size, Glyph::Report, false, name, "")
                } else {
                    widgets::main_button(ui, size, name)
                };
                if report.clicked() {
                    let command = feature::Command::Reports(self.study);
                    let request = feature::Request::To(feature::Kind::Report, command);
                    cx.services.ask(request);
                }
            });
        });
        if wanted {
            cx.requests.push(ViewRequest::Search);
        }
    }

    /// The series of the study, those on the screen with a frame in its colour, and below them
    /// the other studies of the patient.
    fn thumbnails(&mut self, ui: &Ui, stage: Stage, cx: &mut ViewContext) {
        const SPACE: f32 = 12.0;
        /// Around the list, on its ground.
        const MARGIN: f32 = 4.0;
        self.follow_others(ui.ctx(), cx);
        let (edge, side) = (stage.size.edge(), stage.size.thumbnail());
        let width = stage.size.series();
        let room = stage.free(stage.all).y_range().shrink(6.0);
        // From the top, so that nothing moves when a study is unfolded.
        let images = stage.all.left() + edge + side + edge / 2.0;
        let at = pos2(images - edge / 6.0 - width - 2.0 * MARGIN, room.min);
        let mut float = self.float("series", at, Align2::LEFT_TOP);
        float.faded = self.draws(ui);
        let color = look::of_study(cx.place);
        let height = (room.span() - 2.0 * MARGIN).max(side);
        let mut open = None;
        let ground = |ui: &mut Ui, content: &mut dyn FnMut(&mut Ui)| {
            let ground = ui.painter().add(egui::Shape::Noop);
            let frame = egui::Frame::new().inner_margin(Margin::same(MARGIN as i8));
            let shown = frame.show(ui, content);
            let shape = look::shape(ui.ctx(), shown.response.rect, 16.0);
            ui.painter().set(ground, shape);
        };
        let mut content = |ui: &mut Ui| {
            ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
            ui.set_width(width);
            let below = self.others.bar_height();
            let list = ScrollArea::vertical()
                .max_height(height - below)
                .min_scrolled_height(height - below)
                .auto_shrink([false, true]);
            let shown = list.show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                // For the frame of the first one.
                ui.add_space(3.0);
                ui.spacing_mut().item_spacing.y = SPACE;
                for s in &self.series {
                    let is_it = |t: &Tile| t.series() == Some(s.id);
                    // The number of the tile stands on it, also where the frame tells little.
                    let on = match self.tiles.get(self.active) {
                        Some(t) if is_it(t) => Some(self.active),
                        _ => self.tiles.iter().position(is_it),
                    };
                    let on = on.filter(|i| self.is_visible(*i));
                    let card = Card {
                        width,
                        side,
                        frame: on.map(|_| color),
                        of: None,
                    };
                    let (response, picture) = series_thumbnail(ui, s, card, cx.thumbnails);
                    #[cfg(test)]
                    if on == Some(self.active) {
                        self.seen_thumbnail = Some((ui.clip_rect(), response.rect));
                    }
                    // Where the arrow keys or a menu have led, but not away from where the user
                    // has scrolled to.
                    if on == Some(self.active) && self.in_sight != Some(s.id) {
                        self.in_sight = Some(s.id);
                        let around = response.rect.expand(SPACE);
                        let at_once = egui::style::ScrollAnimation::none();
                        ui.scroll_to_rect_animation(around, None, at_once);
                    }
                    if let Some(tile) = on {
                        tile_mark(ui, picture, tile, tile == self.active, color);
                    }
                    if roi::is_roi_series(s) {
                        response.on_hover_text("ROIs of this study. They are shown on its images.");
                        continue;
                    }
                    if documents::may_have(s) && response.clicked() {
                        let request = documents::ask(self.study, Some(s.id));
                        cx.services.ask(request);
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
                self.other_studies(ui, [width, side], cx);
            });
            let overflows = shown.content_size.y > height + 0.5;
            self.others.bar(ui, width, overflows);
        };
        float.show(ui, |ui| ground(ui, &mut content));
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
        let at = stage.all.center_bottom() - vec2(0.0, stage.dock_edge());
        let panel = self.panel(cx);
        let entries = self.dock_entries(panel);
        let mut look = std::mem::take(&mut cx.settings.dock);
        let (tools, changed) = toolbar::items(ui.ctx(), DOCK, &mut look, &entries);
        cx.settings.dock = look;
        if changed {
            cx.requests.push(ViewRequest::SaveSettings);
        }
        // The one that is used has its button, although it is only offered at first.
        let mut tools = tools;
        for entry in entries {
            if let toolbar::Entry::Item(item) = entry
                && item.active
                && matches!(panel, Panel::Filter | Panel::Subtract)
                && !tools.iter().any(|t| t.key == item.key)
            {
                tools.push(item);
            }
        }
        // It would do nothing for other series.
        let phases = self.has_phases();
        tools.retain(|t| t.what != InDock::Phases || phases);
        // At both sides there is room for text in the corners.
        let room = stage.all.width() - 2.0 * (size.edge() + 150.0);
        let step = size.control() + 4.0;
        let fits = ((room - 20.0 - 2.0 * step - 70.0) / step).max(1.0) as usize;
        let tools = toolbar::most_wanted(tools, fits);
        self.float("dock", at, Align2::CENTER_BOTTOM)
            .show(ui, |ui| {
                widgets::dock(ui, size, |ui| {
                    for item in tools {
                        crate::guide::around(ui, DOCK, item.key, |ui| {
                            self.dock_item(ui, size, item, cx)
                        });
                    }
                    let more = plain(ui, size.control(), Glyph::More, false, overflow::MORE, "");
                    crate::guide::seen(ui, DOCK, overflow::MORE, more.rect);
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
        let ctx = ui.ctx();
        let area = Id::unique(("floats", self.id, "dock"));
        if let Some(place) = ctx.memory(|m| m.area_rect(area)) {
            let id = dock_id(ctx);
            // Of two studies the other one has written its notes already.
            if ctx.data(|d| d.get_temp::<Rect>(id)) != Some(place) {
                ctx.request_repaint();
            }
            ctx.data_mut(|d| d.insert_temp(id, place));
        }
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
                self.tools.note_card(ui);
                if changed.inner {
                    cx.requests.push(ViewRequest::SaveSettings);
                }
                return;
            }
            if panel == Panel::Subtract {
                ui.set_max_width(widest.min(880.0));
                widgets::card(ui, |ui| self.subtraction_card(ui, cx));
                self.tools.note_card(ui);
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
                    Panel::Phases => {
                        ui.horizontal(|ui| self.phase_group(ui, height - 8.0, cx));
                    }
                    Panel::Filter => {
                        ui.horizontal(|ui| self.filter_group(ui, height - 8.0, cx));
                    }
                    Panel::Subtract | Panel::Rois => {}
                });
            });
        });
    }

    /// The usual windows by name, the values, and all others with the colours in menus.
    fn contrast(&mut self, ui: &mut Ui, room: f32, height: f32) {
        let (mut usual, _) = self.presets();
        // Who makes a window wants it at hand.
        let own = viewer_engine::own();
        usual.sort_by_key(|p| !own.windows.iter().any(|w| w.name == p.name));
        let state = self.active().map(|c| c.viewport.state().window);
        let now = self.active().and_then(|c| c.viewport.windowing());
        let now = now.map(|w| w.window);
        let mut chosen = None;
        let file = matches!(state, Some(WindowChoice::Default | WindowChoice::PerFrame));
        if segment(ui, height, "Default", file).clicked() {
            chosen = Some(Command::SetWindow(WindowChoice::Default));
        }
        let most = match room {
            r if r < 500.0 => 0,
            r if r < 900.0 => 2,
            _ => 4,
        };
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
                ("100 %", PIXEL_BY_PIXEL, Command::SetZoom(Zoom::Scale(1.0))),
                ("Reset", "Reset (R)", Command::Reset),
            ],
        };
        let mut chosen = None;
        for (word, hint, command) in commands {
            if word_button(ui, height, word, hint).clicked() {
                chosen = Some(command.clone());
            }
        }
        if matches!(tool, MouseTool::Zoom | MouseTool::Move)
            && word_button(ui, height, "True size", "In millimetres on this monitor").clicked()
        {
            self.ask_true_size();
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

    /// The small picture of the body, where the window has room for it. It can be moved.
    fn scout_card(&mut self, ui: &Ui, own: Rect, stage: Stage, cx: &ViewContext) {
        let visible = (0..self.tiles.len()).filter(|i| self.is_visible(*i));
        let has_room = stage.all.width() >= 1000.0 && stage.all.height() >= 640.0;
        if !cx.settings.scout || !has_room || visible.count() > 2 {
            return;
        }
        if !self.has_scout(ui.ctx(), cx.loaded.as_ref()) {
            return;
        }
        let edge = stage.size.edge();
        // Over its own study only: beside the dock, or above it.
        let paired = cx.pair.is_some();
        let bottom = if stage.all.width() >= 1340.0 && !paired {
            stage.all.bottom() - edge
        } else {
            stage.dock_top() - 12.0
        };
        let within = if paired { own } else { stage.all };
        let at = pos2(within.right() - edge, bottom);
        // In a window of another size it begins in its corner again.
        let size = [within.width() as i32, within.height() as i32];
        let faded = self.draws(ui);
        let ctx = ui.ctx();
        let area = Area::new(Id::unique(("place in the body", self.id, size)))
            .order(Order::Middle)
            .pivot(Align2::RIGHT_BOTTOM)
            .default_pos(at)
            .movable(true)
            .constrain_to(within)
            .fade_in(false)
            .show(ctx, |ui| {
                if faded {
                    ui.set_opacity(FADED);
                }
                self.scout(ui, look::of_study(cx.place));
            });
        take(ctx, area.response.rect);
    }

    /// What the two studies have to do with each other, and what is not as it should be.
    fn pair_pill(&mut self, ui: &Ui, own: Rect, stage: Stage, cx: &mut ViewContext) {
        let noted = self.is_noted(cx.settings);
        // Side by side, one of them says it for both, in the middle.
        let beside = cx.stage.is_some() && cx.pair.is_some();
        let has_pair = cx.pair.is_some() && (stage.leads || !beside);
        if !has_pair && !noted {
            return;
        }
        // Hidden controls leave the images free, but not without the warnings.
        if stage.hidden {
            let at = own.center_bottom() - vec2(0.0, 3.0);
            let float = self.float("pair", at, Align2::CENTER_BOTTOM);
            float.show(ui, |ui| {
                ui.horizontal(|ui| {
                    self.warnings(ui, cx);
                    self.pair_row(ui, true, false, cx);
                });
            });
            return;
        }
        let height = stage.size.segments();
        let top = stage.all.top() + stage.size.edge() + stage.size.control() + 8.0;
        let area = if beside { stage.all } else { own };
        let faded = self.draws(ui);
        // Beside each other, or below when the window is small. Never cut.
        let room = stage.free(area).width() - 16.0;
        // In a small window all of it still fits into one line this way.
        let (side, gap) = if room < 520.0 { (9, 4.0) } else { (14, 8.0) };
        let pill = |ui: &mut Ui, content: &mut dyn FnMut(&mut Ui)| {
            let round = (height / 2.0).min(20.0);
            let shown = widgets::floating(ui, round, Margin::symmetric(side, 4), |ui| {
                ui.set_max_width(room - 2.0 * f32::from(side));
                ui.set_min_height(height - 8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.set_min_height(height - 8.0);
                    ui.spacing_mut().item_spacing = vec2(gap, 2.0);
                    if room < 520.0 {
                        ui.spacing_mut().button_padding.x = 6.0;
                    }
                    content(ui);
                });
            });
            shown.response.rect.height()
        };
        self.told_height = 0.0;
        if has_pair {
            let middle = if beside { stage.all } else { stage.free(own) };
            let at = pos2(middle.center().x, top);
            let mut float = self.float("pair", at, Align2::CENTER_TOP);
            float.faded = faded;
            self.told_height = float.show(ui, |ui| {
                pill(ui, &mut |ui| {
                    if !beside {
                        self.warnings(ui, cx);
                    }
                    self.pair_row(ui, false, beside, cx);
                })
            });
        }
        if noted && (beside || !has_pair) {
            let below = if beside {
                stage.told_height - NOTED + 4.0
            } else {
                0.0
            };
            let at = pos2(stage.free(own).center().x, top + below);
            let mut float = self.float("noted", at, Align2::CENTER_TOP);
            float.faded = faded;
            let height = float.show(ui, |ui| pill(ui, &mut |ui| self.warnings(ui, cx)));
            if !beside {
                self.told_height = height;
            }
        }
    }
}

/// The number of the tile that shows a series, full for the one that is used.
pub(super) fn tile_mark(ui: &Ui, picture: Rect, tile: usize, active: bool, color: Color32) {
    let at = picture.right_bottom() - vec2(13.0, 13.0);
    let (ground, ink) = if active {
        (color, look::ON_LIGHT)
    } else {
        (Color32::from_black_alpha(0xc8), color)
    };
    ui.painter()
        .circle(at, 9.0, ground, Stroke::new(1.5, color));
    let words = widgets::line(ui, &(tile + 1).to_string(), 12.0, Weight::Bold, ink, 20.0);
    ui.painter().galley(at - words.size() / 2.0, words, ink);
}

fn panel_is_text(panel: Panel) -> bool {
    matches!(panel, Panel::Slab | Panel::Fusion)
}

/// A word that does something once.
pub(super) fn word_button(ui: &mut Ui, height: f32, word: &str, hint: &str) -> egui::Response {
    let hint = &*keys::told(hint);
    let response = segment(ui, height, word, false);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, hint));
    widgets::tip(response, hint, "")
}

pub(super) fn drop_down(
    ui: &mut Ui,
    height: f32,
    glyph: Glyph,
    name: &str,
    content: impl FnOnce(&mut Ui),
) {
    let button = plain(ui, height, glyph, false, name, "");
    Popup::menu(&button).show(|ui| {
        let height = ui.ctx().content_rect().height() * 0.7;
        ScrollArea::vertical().max_height(height).show(ui, content);
    });
}

pub fn style(ui: &mut Ui) {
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
