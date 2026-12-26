//! "True Size": an image in millimetres of the patient on the monitor, and the sheet on which
//! the user measures a monitor that does not say how large it is.

use super::monitor::{self, Monitor};
use super::tile::Content;
use super::{StudyView, Tile, ViewContext, ViewRequest};
use crate::tasks::{Bus, Message};
use crate::theme;
use eframe::egui::{self, Key, RichText, Sense, TextEdit, Ui, vec2};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use viewer_engine::{
    Command, FrameHeader, MonitorDoubt, Reported, Zoom, pixel_by_ruler, pixel_of_monitor,
    true_scale,
};

/// A monitor that was measured with a ruler.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    pub id: String,
    /// The resolution at that time. With another one the pixels have another size.
    pub pixels: [u32; 2],
    /// Millimetres of one pixel.
    pub pixel: f64,
}

impl Measured {
    pub(super) fn is_of(&self, monitor: &Monitor) -> bool {
        self.id == monitor.id && self.pixels == monitor.pixels
    }
}

/// How large the pixels of a monitor are.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pixel {
    mm: f64,
    by_ruler: bool,
}

/// Of an image that was asked for in true size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shown {
    scale: f64,
    /// To be written on the image: what the size rests on.
    monitor_by_ruler: bool,
    image_by_hand: bool,
}

impl Shown {
    pub fn text(&self) -> &'static str {
        match (self.monitor_by_ruler, self.image_by_hand) {
            (false, false) => "True size",
            (true, false) => "True size, monitor calibrated by hand",
            (_, true) => "True size only as good as the calibration of the image",
        }
    }
}

struct Sheet {
    /// Why it is needed. None when the user asked for it.
    why: Option<MonitorDoubt>,
    /// Of what the lengths were measured: the monitor and the side of the square in pixels.
    of: (Monitor, u32),
    lengths: [String; 2],
}

struct Question {
    request: u64,
    monitor: Monitor,
    /// When, in seconds.
    since: f64,
}

/// Asks a monitor. It may wait for the system for as long as it likes.
pub(super) struct Report(pub fn(&Monitor) -> Option<Reported>);

impl Default for Report {
    fn default() -> Self {
        Self(monitor::report)
    }
}

#[derive(Default)]
pub(super) struct TrueSize {
    /// The active image is to get its true size as soon as the monitor is known.
    wanted: bool,
    /// The monitor below the window, when that was asked, and where the window was.
    pub(super) here: Option<(f64, Option<egui::Rect>, Monitor)>,
    /// What monitors have reported.
    reports: Vec<(Monitor, Option<Reported>)>,
    asked: Option<Question>,
    pub(super) report: Report,
    /// Those that will not be recognised after the next start.
    measured: Vec<Measured>,
    sheet: Option<Sheet>,
}

/// The other size without a fit: one pixel of the screen for each of the image. Not to be mistaken
/// for the true one.
pub(super) const PIXEL_BY_PIXEL: &str = "100 % (pixel by pixel)";

/// The beginning of the reason why an image has no true size.
const REFUSED: &str = "No true size:";
/// For how long the monitor counts as the same, in seconds, while the window stays.
const AGAIN: f64 = 1.0;
/// After so many seconds without an answer the user measures the monitor. An answer that comes
/// later still counts.
const PATIENCE: f64 = 3.0;
/// The square of the sheet, in pixels of the monitor.
const SIDES: [u32; 2] = [200, 1600];

fn length(text: &str) -> f64 {
    text.trim().replace(',', ".").parse().unwrap_or(f64::NAN)
}

impl TrueSize {
    /// Not while a monitor is asked. A sheet waits for the user.
    pub fn settled(&self) -> bool {
        self.sheet.is_some() || !self.wanted
    }
}

impl StudyView {
    pub fn ask_true_size(&mut self) {
        // Also for a series that is still being opened.
        self.true_size.wanted = matches!(
            self.tiles.get(self.active),
            Some(Tile::Waiting(..) | Tile::Open(_))
        );
        if self.no_true_size().is_some() {
            self.problem = None;
        }
    }

    pub fn is_measuring(&self) -> bool {
        self.true_size.sheet.is_some()
    }

    /// Why the last image that was asked for has no true size.
    pub fn no_true_size(&self) -> Option<&str> {
        self.problem.as_deref().filter(|p| p.starts_with(REFUSED))
    }

    /// Types what a ruler shows on a monitor with pixels of `mm`. Not before the sheet was drawn.
    pub fn type_lengths(&mut self, mm: f64) -> bool {
        let Some(sheet) = self.true_size.sheet.as_mut().filter(|s| s.of.1 > 0) else {
            return false;
        };
        sheet.lengths = [0, 1].map(|_| format!("{:.1}", f64::from(sheet.of.1) * mm));
        true
    }

    pub(super) fn monitor_reported(&mut self, request: u64, report: Option<Reported>) {
        let asked = self.true_size.asked.take_if(|q| q.request == request);
        if let Some(Question { monitor, .. }) = asked {
            self.true_size.reports.push((monitor, report));
        }
    }

    fn monitor_here(&mut self, ctx: &egui::Context) -> Monitor {
        let (now, window) = ctx.input(|i| (i.time, i.viewport().inner_rect));
        if let Some((then, place, monitor)) = &self.true_size.here
            && now - then < AGAIN
            && *place == window
        {
            return monitor.clone();
        }
        let monitor = monitor::below(ctx);
        self.true_size.here = Some((now, window, monitor.clone()));
        monitor
    }

    /// None while the monitor is asked, but not for ever.
    fn pixel_of(
        &mut self,
        ctx: &egui::Context,
        monitor: &Monitor,
        cx: &ViewContext,
    ) -> Option<Result<Pixel, MonitorDoubt>> {
        let mut measured = cx.settings.monitors.iter().chain(&self.true_size.measured);
        if let Some(found) = measured.find(|m| m.is_of(monitor)) {
            let (mm, by_ruler) = (found.pixel, true);
            return Some(Ok(Pixel { mm, by_ruler }));
        }
        if !monitor.is_known() {
            return Some(Err(MonitorDoubt::Silent));
        }
        let state = &mut self.true_size;
        if let Some((_, report)) = state.reports.iter().find(|(m, _)| m == monitor) {
            let mm = pixel_of_monitor(report.as_ref(), monitor.pixels);
            let by_ruler = false;
            return Some(mm.map(|mm| Pixel { mm, by_ruler }));
        }
        let now = ctx.input(|i| i.time);
        if let Some(asked) = state.asked.as_ref().filter(|q| q.monitor == *monitor) {
            let left = asked.since + PATIENCE - now;
            if left <= 0.0 {
                return Some(Err(MonitorDoubt::Silent));
            }
            ctx.request_repaint_after(Duration::from_secs_f64(left));
            return None;
        }
        self.requests += 1;
        let (view, request) = (self.id, self.requests);
        state.asked = Some(Question {
            request,
            monitor: monitor.clone(),
            since: now,
        });
        ctx.request_repaint_after(Duration::from_secs_f64(PATIENCE));
        let (of, report) = (monitor.clone(), state.report.0);
        // Not with the questions to the library, which would wait for it.
        let asking = cx.services.tasks.detached("monitor", move |bus: &Bus| {
            let answer = super::Answer::Monitor(request, report(&of));
            bus.send(Message::View(view, answer));
        });
        if asking.is_err() {
            state.reports.push((monitor.clone(), None));
            return Some(Err(MonitorDoubt::Silent));
        }
        None
    }

    /// Before the other tiles follow. Images in true size stay so while the window goes to
    /// another monitor and while the images change, until the user changes the size.
    pub(super) fn keep_true_size(&mut self, ui: &Ui, cx: &ViewContext) {
        let tiles = &mut self.tiles;
        for content in tiles.iter_mut().filter_map(|t| t.content_mut()) {
            let set = |s: Shown| content.viewport.state().zoom == Zoom::Scale(s.scale);
            content.true_size = content.true_size.filter(|s| set(*s));
        }
        let holds = |t: &super::Tile| t.content().is_some_and(|c| c.true_size.is_some());
        if !self.true_size.wanted && !self.tiles.iter().any(holds) {
            return;
        }
        let monitor = self.monitor_here(ui.ctx());
        let Some(pixel) = self.pixel_of(ui.ctx(), &monitor, cx) else {
            return;
        };
        if std::mem::take(&mut self.true_size.wanted) {
            self.begin_true_size(&monitor, pixel, ui);
        }
        for content in self.tiles.iter_mut().filter_map(|t| t.content_mut()) {
            let Some(before) = content.true_size else {
                continue;
            };
            let Some(header) = content.header_of(content.viewport.state().frame) else {
                continue;
            };
            content.true_size = pixel.ok().and_then(|p| shown(&header, p).ok());
            let new = content.true_size.filter(|s| s.scale != before.scale);
            if let Some(new) = new {
                let zoom = Command::SetZoom(Zoom::Scale(new.scale));
                content.viewport.apply_unrecorded(zoom);
            }
        }
    }

    fn begin_true_size(&mut self, monitor: &Monitor, pixel: Result<Pixel, MonitorDoubt>, ui: &Ui) {
        let Some(content) = self.active_mut() else {
            let tile = self.tiles.get(self.active);
            self.true_size.wanted = matches!(tile, Some(Tile::Waiting(..)));
            return;
        };
        let Some(header) = content.header_of(content.viewport.state().frame) else {
            self.true_size.wanted = true;
            return;
        };
        // Nobody has to measure a monitor for an image that has no true size.
        let known = pixel.unwrap_or(Pixel {
            mm: 0.25,
            by_ruler: true,
        });
        let result = shown(&header, known);
        match (result, pixel) {
            (Err(why), _) => self.problem = Some(format!("{REFUSED} {why}")),
            (Ok(_), Err(doubt)) => {
                self.true_size.wanted = true;
                self.true_size.sheet.get_or_insert_with(|| Sheet {
                    why: Some(doubt),
                    of: (monitor.clone(), 0),
                    lengths: Default::default(),
                });
            }
            (Ok(new), Ok(_)) => {
                content.apply(Command::SetZoom(Zoom::Scale(new.scale)));
                content.true_size = Some(new);
                // The monitor has answered after all.
                let empty =
                    |s: &mut Sheet| s.why.is_some() && s.lengths.iter().all(String::is_empty);
                self.true_size.sheet.take_if(empty);
                ui.ctx().request_repaint();
            }
        }
    }

    pub fn measure_monitor(&mut self, ctx: &egui::Context) {
        let monitor = self.monitor_here(ctx);
        self.true_size.sheet = Some(Sheet {
            why: None,
            of: (monitor, 0),
            lengths: Default::default(),
        });
    }

    /// The sheet with the square to be measured.
    pub(super) fn measuring(&mut self, ui: &Ui, cx: &mut ViewContext) {
        if self.true_size.sheet.is_none() {
            return;
        }
        let ctx = ui.ctx();
        let monitor = self.monitor_here(ctx);
        let known = self.pixel_of(ctx, &monitor, cx);
        let Some(mut sheet) = self.true_size.sheet.take() else {
            return;
        };
        let room = ctx.content_rect().size() - vec2(64.0, 330.0);
        let room = room.min_elem() * ctx.pixels_per_point();
        let side = (room.max(0.0) as u32 / 100 * 100).clamp(SIDES[0], SIDES[1]);
        if sheet.of.0 != monitor || sheet.of.1 != side {
            // What was typed is of another square.
            sheet.of = (monitor.clone(), side);
            sheet.lengths = Default::default();
        }
        let mut close = false;
        let mut new = None;
        let mut forget = false;
        let id = ui.scope_id().with("measure-monitor");
        let modal = egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(440.0_f32.max(side as f32 / ui.ctx().pixels_per_point()));
            ui.heading("Calibrate Monitor");
            if let Some(why) = sheet.why {
                ui.label(why.to_string());
            }
            ui.label(match known {
                Some(Ok(p)) if p.by_ruler => {
                    format!("Calibrated by hand: a pixel has {:.4} mm.", p.mm)
                }
                Some(Ok(p)) => format!("The monitor reports pixels of {:.4} mm.", p.mm),
                _ => "Hold a ruler on the monitor and measure the bright square.".into(),
            });
            ui.weak("In a larger window the square is larger and the result more exact.");
            ui.add_space(6.0);
            square(ui, side);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (text, name) in sheet.lengths.iter_mut().zip(["Width", "Height"]) {
                    let label = ui.label(name);
                    let edit = TextEdit::singleline(text).desired_width(64.0);
                    ui.add(edit).labelled_by(label.id);
                    ui.label("mm");
                    ui.add_space(8.0);
                }
            });
            let empty = sheet.lengths.iter().any(|t| t.trim().is_empty());
            let lengths = [0, 1].map(|i| length(&sheet.lengths[i]));
            let found = pixel_by_ruler(f64::from(side), lengths);
            match found {
                Ok(mm) => ui.label(format!("A pixel has {mm:.4} mm.")),
                Err(why) if empty => ui.weak(why.to_string()),
                Err(why) => ui.label(RichText::new(why.to_string()).color(theme::ERROR)),
            };
            if !monitor.is_known() {
                ui.weak(
                    "This monitor has no name of its own, so this counts until the program ends.",
                );
            }
            ui.horizontal(|ui| {
                let save = ui.add_enabled(found.is_ok(), egui::Button::new("Save"));
                let enter = ui.input(|i| i.key_pressed(Key::Enter)) && found.is_ok();
                if save.clicked() || enter {
                    new = found.ok();
                    close = true;
                }
                if matches!(known, Some(Ok(p)) if p.by_ruler) {
                    forget = ui.button("Remove Calibration").clicked();
                    close |= forget;
                }
                close |= ui.button("Cancel").clicked();
            });
        });
        close |= modal.should_close();
        if new.is_some() || forget {
            self.true_size.measured.retain(|m| !m.is_of(&monitor));
            cx.settings.monitors.retain(|m| !m.is_of(&monitor));
        }
        if let Some(pixel) = new {
            let measured = Measured {
                id: monitor.id.clone(),
                pixels: monitor.pixels,
                pixel,
            };
            if monitor.is_known() {
                cx.settings.monitors.push(measured);
            } else {
                self.true_size.measured.push(measured);
            }
        }
        if new.is_some() || forget {
            cx.requests.push(ViewRequest::SaveSettings);
            ctx.request_repaint();
        }
        if !close {
            self.true_size.sheet = Some(sheet);
        } else if new.is_none() {
            self.true_size.wanted = false;
        }
    }
}

fn shown(header: &FrameHeader, pixel: Pixel) -> Result<Shown, viewer_engine::NoTrueSize> {
    Ok(Shown {
        scale: true_scale(header, pixel.mm)?,
        monitor_by_ruler: pixel.by_ruler,
        image_by_hand: header.by_hand,
    })
}

/// `side` pixels of the monitor, with sharp edges.
fn square(ui: &mut Ui, side: u32) {
    let points = side as f32 / ui.ctx().pixels_per_point();
    ui.vertical_centered(|ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(points, points), Sense::hover());
        let from = egui::emath::GuiRounding::round_to_pixels(rect.min, ui.ctx().pixels_per_point());
        let rect = egui::Rect::from_min_size(from, vec2(points, points));
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(225));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Image, true, "Square to be measured")
        });
    });
}

impl Content {
    pub fn true_size_text(&self) -> Option<&'static str> {
        let shown = self.true_size?;
        let still = self.viewport.state().zoom == Zoom::Scale(shown.scale);
        still.then(|| shown.text())
    }
}
