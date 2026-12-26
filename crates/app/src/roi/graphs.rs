//! The panels "Histogram of Selected ROI" and "Plot" of Horos: how often each value is under an
//! ROI, and the values along a line. Both follow the ROI that is selected.

use super::floating::told;
use super::images::{Facts, Place};
use super::list::{self, Bars};
use super::sheet::{Kept, Sheet};
use super::values::{self, number};
use super::worker::Job;
use super::{Canvas, Rois};
use crate::theme;
use eframe::egui::{
    Align, Align2, Color32, CursorIcon, Layout, Painter, Role, Sense, Slider, Stroke, Ui, Vec2,
    WidgetInfo, pos2, remap, vec2,
};
use std::sync::Arc;
use viewer_engine::{CancelToken, FrameHeader, FrameSource, LoadedFrame, PixelUnit};
use viewer_roi::{
    Channel, Histogram, HistogramSpec, LengthUnit, Profile, Roi, Sample, Shape, Spacing,
};
use viewer_roi_tools::{ImageKey, RoiId};

/// More cannot be told apart in the panel.
const MOST_BINS: usize = 256;
/// The picture of a panel, until somebody makes it larger.
pub const USUAL: Vec2 = vec2(300.0, 110.0);
const LARGE: Vec2 = vec2(620.0, 320.0);
const LARGEST: Vec2 = vec2(1200.0, 800.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Histogram,
    Profile,
}

/// What is asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    /// With so many bins.
    Histogram(usize),
    /// With distances in this scale.
    Profile(Spacing),
}

#[derive(Debug)]
pub enum Found {
    Histogram(Histogram),
    Profile(Profile),
}

/// Which outline on which state of the image, and what of it.
type Asked = (Arc<Roi>, u64, Wish);

fn is_same(a: &Asked, b: &Asked) -> bool {
    Arc::ptr_eq(&a.0, &b.0) && a.1 == b.1 && a.2 == b.2
}

pub struct Graph {
    bins: usize,
    /// One job at a time, whatever is changed meanwhile.
    asked: Option<Asked>,
    found: Option<(Asked, Result<Found, String>)>,
    /// The bin that was clicked.
    chosen: Option<usize>,
    /// The line of the profile, as one picture.
    line: Option<Kept>,
}

#[cfg(test)]
impl Graph {
    pub fn result(&self) -> Option<&Found> {
        self.found.as_ref()?.1.as_ref().ok()
    }

    /// Whether it has the values of the selected ROI as it is.
    pub fn is_of(&self, rois: &Rois) -> bool {
        let now = rois.selected_alone();
        let of = self.found.as_ref().map(|f| &f.0.0);
        of.zip(now).is_some_and(|(a, (_, b))| Arc::ptr_eq(a, &b))
    }
}

/// On the thread of the worker.
pub(super) fn work(
    roi: &Roi,
    place: &Place,
    frame: Option<Arc<LoadedFrame>>,
    wish: Wish,
    images: &crate::films::Source,
) -> Result<Found, String> {
    let read = || images.decode(&place.source, &CancelToken::default());
    let frame = match frame {
        Some(frame) => frame,
        None => Arc::new(read().map_err(|_| "the image cannot be read".to_owned())?),
    };
    match wish {
        Wish::Histogram(bins) => {
            let spec = HistogramSpec { bins, range: None };
            let made = roi.histogram(&frame.frame, Channel::Value, spec);
            made.map(Found::Histogram)
        }
        Wish::Profile(spacing) => {
            let made = roi.profile(&frame.frame, Channel::Value, spacing);
            made.map(Found::Profile)
        }
    }
    .map_err(|e| e.to_string())
}

/// The value with its unit, and the SUV when the image has another unit and a factor for it.
fn with_unit(value: f64, header: &FrameHeader, unit: &str) -> String {
    let suv = header.suv_factor;
    let suv = suv.filter(|_| header.unit != PixelUnit::SuvBodyWeight);
    let suv = suv.map_or(String::new(), |f| format!(" (SUV {:.2})", value * f));
    format!("{} {unit}{suv}", number(value))
}

/// What a bin has, for the line below the bars.
pub(super) fn of_bin(h: &Histogram, bin: usize, facts: &Facts) -> String {
    let unit = values::unit_of(facts);
    let edge = |i: usize| h.first + h.width * i as f64;
    let all: u64 = h.counts.iter().sum();
    let n = h.counts.get(bin).copied().unwrap_or(0);
    let part = n as f64 / all.max(1) as f64 * 100.0;
    let range = if h.width == 0.0 {
        with_unit(h.first, &facts.header, unit)
    } else {
        let to = with_unit(edge(bin + 1), &facts.header, unit);
        format!("{} to {to}", number(edge(bin)))
    };
    let pixels = super::store::count(n as usize, "pixel", "pixels");
    format!("{range}: {pixels}, {part:.1} %")
}

/// The sample at a part of the way, from 0 to 1.
fn sample_at(profile: &Profile, part: f32) -> Option<&Sample> {
    let last = profile.samples.last()?.distance;
    let at = f64::from(part.clamp(0.0, 1.0)) * last;
    let near =
        |a: &&Sample, b: &&Sample| (a.distance - at).abs().total_cmp(&(b.distance - at).abs());
    profile.samples.iter().min_by(near)
}

impl Rois {
    pub(super) fn selected_alone(&self) -> Option<(RoiId, Arc<Roi>)> {
        let mut selected = self.editor.selection().iter();
        let id = *selected.next().filter(|_| selected.next().is_none())?;
        Some((id, Arc::clone(self.document.get(id)?)))
    }

    pub fn start_graph(&mut self, kind: Kind) {
        self.finish_form();
        *self.graph(kind) = Some(Graph {
            bins: list::BINS.bins,
            asked: None,
            found: None,
            chosen: None,
            line: None,
        });
    }

    fn graph(&mut self, kind: Kind) -> &mut Option<Graph> {
        match kind {
            Kind::Histogram => &mut self.graphs[0],
            Kind::Profile => &mut self.graphs[1],
        }
    }

    pub(super) fn graph_made(&mut self, kind: Kind, found: Result<Found, String>) {
        if let Some(graph) = self.graph(kind)
            && let Some(asked) = graph.asked.take()
        {
            graph.found = Some((asked, found));
        }
    }

    /// The ROI that a panel is about, with its image.
    fn graph_of(&mut self, kind: Kind) -> Result<(Arc<Roi>, ImageKey, Arc<Facts>), &'static str> {
        const WAIT: &str = "The description of the image is not known yet";
        let (id, roi) = self.selected_alone().ok_or(match kind {
            Kind::Histogram => "Select one ROI with an area",
            Kind::Profile => "Select one line or open polygon",
        })?;
        let fits = match kind {
            Kind::Histogram => list::has_area(&roi.shape),
            Kind::Profile => matches!(roi.shape, Shape::Length { .. } | Shape::OpenPolygon(_)),
        };
        if !fits {
            return Err(match kind {
                Kind::Histogram => "This ROI has no area. Select another one.",
                Kind::Profile => "Only a line or an open polygon has values along it.",
            });
        }
        let key = self.document.image_of(id).ok_or(WAIT)?;
        self.know(&[key]);
        let facts = self.images.facts(key).cloned().ok_or(WAIT)?;
        Ok((roi, key, facts))
    }

    /// Unless it is there already for this state.
    fn ask_for(&mut self, kind: Kind, key: ImageKey, now: &Asked) {
        let frame = self.on_screen.iter().find(|c| c.1.key == key);
        let frame = frame.map(|c| Arc::clone(&c.1.frame));
        // The one on the screen may still have the values of before a change.
        let frame = frame.filter(|f| self.book_seen == 0 && f.header.slab.is_none());
        let place = self.images.place(key).cloned();
        let Some(graph) = self.graph(kind) else {
            return;
        };
        let is_known = graph.found.as_ref().is_some_and(|f| is_same(&f.0, now));
        let (Some(place), false, None) = (place, is_known, &graph.asked) else {
            return;
        };
        graph.asked = Some(now.clone());
        self.ask(Job::Graph(kind, Arc::clone(&now.0), place, frame, now.2));
    }

    pub(super) fn graph_windows(&mut self, ui: &Ui) {
        let before = self.marked.take();
        self.graph_window(ui, Kind::Histogram);
        self.graph_window(ui, Kind::Profile);
        if self.marked != before {
            ui.ctx().request_repaint();
        }
    }

    fn graph_window(&mut self, ui: &Ui, kind: Kind) {
        let Some(graph) = self.graph(kind) else {
            return;
        };
        let mut bins = graph.bins;
        let of = self.graph_of(kind);
        if let Ok((roi, key, facts)) = &of
            // The outline in the document is not the one under the pointer.
            && !self.editor.is_active()
        {
            let wish = match kind {
                Kind::Histogram => Wish::Histogram(bins),
                Kind::Profile => Wish::Profile(facts.spacing_of(roi).0),
            };
            let now = (Arc::clone(roi), self.epoch, wish);
            self.ask_for(kind, *key, &now);
        }
        let on_slab = matches!(&of, Ok((_, key, _)) if self.slab_on(*key).is_some());
        // Not in the way of the borrow of the rest.
        let Some(mut graph) = self.graph(kind).take() else {
            return;
        };
        let (title, side) = match kind {
            Kind::Histogram => ("Histogram of Selected ROI", Align::Min),
            Kind::Profile => ("Plot of Selected ROI", Align::Max),
        };
        let epoch = self.epoch;
        let mut mark = None;
        let mut size = self.graph_size;
        let open = self.floating_wide(ui, side, title, size.x, |ui| {
            let (roi, key, facts) = match &of {
                Ok(of) => of,
                Err(why) => {
                    told(ui, *why, theme::DIM);
                    return;
                }
            };
            let name = roi.name.lines().next().filter(|n| !n.is_empty());
            ui.label(name.unwrap_or(list::kind(&roi.shape)));
            if on_slab {
                told(ui, super::slab::ALONE, theme::WARN);
            }
            if facts.header.changed {
                told(ui, viewer_engine::CHANGED, theme::WARN);
            }
            let found = graph.found.as_ref();
            let found = found.filter(|((of, at, _), _)| Arc::ptr_eq(of, roi) && *at == epoch);
            match found.map(|f| &f.1) {
                None => {
                    ui.add_space(size.y);
                    ui.weak("Pixel values: \u{2026}");
                }
                Some(Err(why)) => told(ui, format!("Pixel values: {why}"), theme::TEXT),
                Some(Ok(Found::Histogram(h))) => {
                    let bars = Bars {
                        size,
                        chosen: graph.chosen,
                    };
                    let (bars, hovered) = list::bars(ui, h, values::unit_of(facts), bars);
                    if let Some(bin) = hovered.filter(|_| bars.clicked()) {
                        graph.chosen = (graph.chosen != Some(bin)).then_some(bin);
                    }
                    let chosen = graph.chosen.filter(|c| *c < h.counts.len());
                    told(
                        ui,
                        match hovered.or(chosen) {
                            Some(bin) => of_bin(h, bin, facts),
                            None => "Point at a bar, click to keep it".into(),
                        },
                        theme::TEXT,
                    );
                    let all: u64 = h.counts.iter().sum();
                    ui.label(format!("Total: {all} pixels"));
                }
                Some(Ok(Found::Profile(p))) => {
                    let at = plot(ui, size.y, p, facts, roi, &mut graph.line);
                    mark = at.map(|at| (*key, at));
                }
            }
            if kind == Kind::Histogram {
                let slider = Slider::new(&mut bins, 4..=MOST_BINS).logarithmic(true);
                if ui.add(slider.text("bars")).changed() {
                    graph.chosen = None;
                }
            }
            grip(ui, &mut size);
        });
        self.graph_size = size;
        graph.bins = bins;
        self.marked = self.marked.or(mark);
        if open {
            *self.graph(kind) = Some(graph);
        }
    }

    /// What the open panel has, for `--flow`.
    pub fn graph_text(&self) -> Option<String> {
        let found = self.graphs.iter().flatten().next()?.found.as_ref()?;
        Some(match found.1.as_ref().ok()? {
            Found::Histogram(h) => format!("{} pixels", h.counts.iter().sum::<u64>()),
            Found::Profile(p) => {
                let (min, max) = (number(p.min), number(p.max));
                format!("{} pixels, {min} to {max}", p.samples.len())
            }
        })
    }

    /// A panel is still waiting for its values.
    pub(super) fn graphs_wait(&self) -> bool {
        self.graphs.iter().flatten().any(|g| g.asked.is_some())
    }

    /// The place on the image that the pointer has in the plot.
    pub(super) fn graph_mark(&self, painter: &Painter, canvas: &Canvas) {
        if let Some((_, at)) = self.marked.filter(|m| m.0 == canvas.key) {
            let at = canvas.to_screen(at);
            painter.circle_stroke(at, 6.0, Stroke::new(3.5, Color32::from_black_alpha(160)));
            painter.circle_stroke(at, 6.0, Stroke::new(2.0, theme::WARN));
        }
    }
}

/// At the lower right of a panel, to make its picture larger.
fn grip(ui: &mut Ui, size: &mut Vec2) {
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Splitter, true, GRIP));
        let line = Stroke::new(
            1.5,
            if response.hovered() {
                theme::TEXT
            } else {
                theme::DIM
            },
        );
        for by in [4.0, 9.0, 14.0] {
            let corner = rect.right_bottom();
            ui.painter()
                .line_segment([corner - vec2(by, 0.0), corner - vec2(0.0, by)], line);
        }
        if response.dragged() {
            *size = (*size + response.drag_delta()).clamp(USUAL, LARGEST);
        }
        if response.double_clicked() {
            *size = if *size == USUAL { LARGE } else { USUAL };
        }
        response
            .on_hover_cursor(CursorIcon::ResizeNwSe)
            .on_hover_text("Drag for another size, double-click for a large or the usual one");
    });
}

pub const GRIP: &str = "Size of the panel";

/// The curve with its values. Returns the place on the image that is pointed at.
fn plot(
    ui: &mut Ui,
    height: f32,
    profile: &Profile,
    facts: &Facts,
    roi: &Roi,
    kept: &mut Option<Kept>,
) -> Option<viewer_roi::Point> {
    let unit = values::unit_of(facts);
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, theme::IMAGE);
    let last = profile.samples.last()?.distance;
    // Below the largest and above the smallest value, which are written there.
    let inner = rect.shrink2(vec2(4.0, 17.0));
    let (low, high) = (profile.min, profile.max);
    let x = |s: &Sample| {
        let part = if last > 0.0 { s.distance / last } else { 0.0 };
        inner.left() + part as f32 * inner.width()
    };
    let y = |v: f64| {
        if high > low {
            remap(
                v,
                low..=high,
                f64::from(inner.bottom())..=f64::from(inner.top()),
            ) as f32
        } else {
            inner.center().y
        }
    };
    if let Some(mut sheet) = Sheet::new(ui.ctx(), rect) {
        let color = super::paint::color_of(roi);
        let dark = roi.color.iter().sum::<f32>() < 0.6;
        let color = if dark { theme::ACCENT } else { color };
        let place = |s: &Sample| Some(pos2(x(s), y(s.value?)));
        for pair in profile.samples.windows(2) {
            // Beside the image there is nothing, and not a value of 0.
            if let (Some(a), Some(b)) = (place(&pair[0]), place(&pair[1])) {
                sheet.line([a, b], 1.5, color);
            }
        }
        if let [only] = &profile.samples[..]
            && let Some(at) = place(only)
        {
            sheet.line([at, at], 3.0, color);
        }
        sheet.show(&painter, kept);
    }
    let font = theme::font(theme::SMALL);
    for (at, align, value) in [
        (rect.left_top() + vec2(4.0, 1.0), Align2::LEFT_TOP, high),
        (
            rect.left_bottom() + vec2(4.0, -1.0),
            Align2::LEFT_BOTTOM,
            low,
        ),
    ] {
        let text = format!("{} {unit}", number(value));
        painter.text(at, align, text, font.clone(), theme::DIM);
    }
    let (spacing, why) = facts.spacing_of(roi);
    let hovered = response.hover_pos();
    let sample = hovered.and_then(|at| {
        let part = (at.x - inner.left()) / inner.width().max(1.0);
        sample_at(profile, part)
    });
    let short = |v: f64| match spacing.unit() {
        LengthUnit::Millimetre => crate::length::exact(v),
        LengthUnit::Pixel => format!("{v:.1} pixels"),
    };
    let text = match sample {
        Some(s) => {
            painter.vline(x(s), rect.y_range(), Stroke::new(1.0, theme::DIM));
            let value = s.value.map(|v| with_unit(v, &facts.header, unit));
            let value = value.unwrap_or("outside of the image".into());
            format!("At {}: {value}", short(s.distance))
        }
        None => "Point at the curve for the place".into(),
    };
    told(ui, text, theme::TEXT);
    ui.label(format!(
        "Min {}  Max {}  Difference {} {unit}",
        number(low),
        number(high),
        number(high - low)
    ));
    let count = super::store::count(profile.samples.len(), "pixel", "pixels");
    ui.label(format!("{count} along {}", values::length(last, spacing)));
    if let Some(why) = why {
        told(ui, format!("In pixels: {why}"), theme::DIM);
    }
    sample.map(|s| s.at)
}
