//! The left side: albums, sources, and what goes on.

use super::albums::DraggedStudies;
use super::fit::RowSize;
use super::split::{self, PADDING, divider, part};
use super::{Browser, BrowserContext, Request};
use crate::feature::{self, Command, FeatureTab, Kind};
use crate::look::{self, DIM, INK, Weight, widgets};
use crate::theme::{self, Symbol};
use eframe::egui::{self, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use viewer_pacs::NodeId;

/// A DICOM node that images can come from or go to.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub node: NodeId,
    pub name: String,
    pub address: String,
    pub for_send: bool,
    /// The library of another viewer, which can be looked through.
    pub shared: bool,
}

/// Work that takes a while, without names of patients.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub title: String,
    pub detail: String,
    /// `None` while the end is not known.
    pub part: Option<f32>,
    /// Where there is more about it.
    pub tab: Option<FeatureTab>,
}

/// Least height of a part of the side.
const LEAST: f32 = 60.0;
const ACTIVITY_ROW: f32 = 42.0;

impl Browser {
    pub(super) fn side(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let rect = ui.max_rect();
        let panes = &mut cx.settings.panes;
        let most = (rect.height() - 2.0 * LEAST).max(LEAST);
        let activity = panes.activity.clamp(LEAST, most);
        let most = (rect.height() - LEAST - activity).max(LEAST);
        let sources = panes.sources.clamp(LEAST, most);
        let second = rect.bottom() - activity;
        let first = second - sources;
        let (upper, rest) = rect.split_top_bottom_at_y(first);
        let (middle, lower) = rest.split_top_bottom_at_y(second);
        part(ui, upper, "side-albums", |ui| self.albums(ui));
        part(ui, middle, "side-sources", |ui| self.sources(ui, cx));
        part(ui, lower, "side-activity", |ui| activities(ui, cx));

        for y in [first, second] {
            let color = egui::Color32::from_white_alpha(0x14);
            let across = rect.x_range().shrink(PADDING);
            ui.painter().hline(across, y, Stroke::new(1.0, color));
        }
        let line = |y: f32| Rect::from_x_y_ranges(rect.x_range(), y - 0.5..=y + 0.5);
        let panes = &mut cx.settings.panes;
        let (by, a) = divider(ui, line(first), "Divider of albums and sources");
        if by != 0.0 {
            panes.sources = (sources - by).max(LEAST);
        }
        let (by, b) = divider(ui, line(second), "Divider of sources and activity");
        if by != 0.0 {
            panes.activity = (activity - by).max(LEAST);
            panes.sources = (sources + by).max(LEAST);
        }
        if a.double_clicked() || b.double_clicked() {
            let usual = split::Panes::default();
            (panes.sources, panes.activity) = (usual.sources, usual.activity);
        }
        if [&a, &b]
            .iter()
            .any(|d| d.drag_stopped() || d.double_clicked())
        {
            cx.requests.push(Request::SaveSettings);
        }
    }

    fn sources(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let body = split::title(ui, ui.max_rect(), "Sources", "Sources");
        part(ui, body, "source-rows", |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let own = format!("{} DB", cx.library_name);
                    let row = Row {
                        text: &own,
                        spoken: format!("Source {own}"),
                        count: None,
                        on: true,
                        bold: true,
                        size: self.rows,
                    };
                    let shown = row.ui(ui, &super::icons::Drive);
                    if shown.clicked() {
                        self.show_album(None);
                    }
                    shown.on_hover_text("The library on this computer");
                    for other in &cx.databases {
                        let name = other.name();
                        let row = Row {
                            text: &name,
                            spoken: format!("Database {name}"),
                            count: None,
                            on: false,
                            bold: false,
                            size: self.rows,
                        };
                        let shown = row.ui(ui, &super::icons::Drive);
                        if shown.clicked() {
                            let folder = Some(other.folder.clone());
                            cx.requests.push(Request::Databases(folder));
                        }
                        shown.on_hover_text(other.folder.to_string_lossy());
                    }
                    for source in &cx.sources.clone() {
                        self.node_row(ui, source, cx);
                    }
                });
        });
    }

    fn node_row(&mut self, ui: &mut Ui, source: &Source, cx: &mut BrowserContext) {
        let row = Row {
            text: &source.name,
            spoken: format!("Node {}", source.name),
            count: None,
            on: false,
            bold: false,
            size: self.rows,
        };
        let shown = row.ui(ui, &super::icons::Node);
        if shown.dnd_hover_payload::<DraggedStudies>().is_some() {
            let color = if source.for_send {
                theme::ACCENT
            } else {
                theme::LINE
            };
            let stroke = Stroke::new(1.0, color);
            let painter = ui.painter();
            painter.rect_stroke(shown.rect, look::radius(7.0), stroke, StrokeKind::Inside);
        }
        if let Some(dragged) = shown.dnd_release_payload::<DraggedStudies>() {
            if source.for_send {
                let command = Command::SendTo(source.node, dragged.0.clone());
                let services = cx.services;
                services.ask(feature::Request::To(Kind::Pacs, command));
            } else {
                let text = format!("Nothing is sent to {}: it is not for sending.", source.name);
                self.say(text, true);
            }
        }
        if shown.clicked() && source.shared {
            let command = Command::Browse(source.node);
            cx.services.ask(feature::Request::To(Kind::Pacs, command));
        } else if shown.clicked() {
            let text = "This is a DICOM destination node: you cannot browse its content. You can \
                        only drag & drop studies on it.";
            self.say(text, false);
        }
        shown.context_menu(|ui| {
            let show = |tab| {
                let tab = FeatureTab(Kind::Pacs, tab);
                cx.services.ask(feature::Request::Show(tab));
            };
            if ui.button("Query…").clicked() {
                show(crate::pacs::QUERY);
            }
            if ui.button("Nodes and listener…").clicked() {
                show(crate::pacs::SETTINGS);
            }
        });
        shown.on_hover_text(&source.address);
    }
}

fn activities(ui: &mut Ui, cx: &BrowserContext) {
    let body = split::title(ui, ui.max_rect(), "Activity", "Activity");
    part(ui, body, "activity-rows", |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for activity in &cx.activity {
                    activity_row(ui, activity, cx);
                }
            });
    });
}

pub(super) fn activity_row(ui: &mut Ui, activity: &Activity, cx: &BrowserContext) {
    let size = vec2(ui.available_width(), ACTIVITY_ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let Activity {
        title,
        detail,
        part,
        tab,
    } = activity;
    response.widget_info(|| {
        WidgetInfo::labeled(Role::Button, true, format!("Activity: {title}. {detail}"))
    });
    split::ground(ui, rect, false, response.hovered());
    let painter = ui.painter();
    let inner = rect.shrink2(vec2(PADDING, 4.0));
    for (y, text, color) in [(0.0, title, INK), (15.0, detail, DIM)] {
        let galley = widgets::line(ui, text, 12.0, Weight::Medium, color, inner.width());
        painter.galley(inner.min + vec2(0.0, y), galley, color);
    }
    let bar = Rect::from_min_size(
        pos2(inner.left(), inner.bottom() - 3.0),
        vec2(inner.width(), 3.0),
    );
    painter.rect_filled(bar, 1.5, look::hovered());
    if let Some(part) = part {
        let done = vec2(bar.width() * part.clamp(0.0, 1.0), bar.height());
        painter.rect_filled(Rect::from_min_size(bar.min, done), 1.5, INK);
    }
    if let Some(tab) = tab.filter(|_| response.clicked()) {
        cx.services.ask(feature::Request::Show(tab));
    }
}

/// A line of the lists at the left.
pub struct Row<'a> {
    pub text: &'a str,
    /// For screen readers and tests.
    pub spoken: String,
    pub count: Option<u32>,
    pub on: bool,
    pub bold: bool,
    pub size: RowSize,
}

impl Row<'_> {
    pub fn ui(self, ui: &mut Ui, icon: &dyn Symbol) -> egui::Response {
        let size = vec2(ui.available_width(), self.size.height());
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, self.on, &self.spoken));
        split::ground(ui, rect, self.on, response.hovered());
        if response.has_focus() {
            split::frame(ui, rect);
        }
        let painter = ui.painter();
        let middle = rect.center().y;
        let number = self.count.map(|n| n.to_string()).unwrap_or_default();
        let number = widgets::line(ui, &number, 12.0, Weight::Medium, DIM, 60.0);
        let right = rect.right() - PADDING - number.size().x;
        let at = pos2(right, middle - number.size().y / 2.0);
        painter.galley(at, number, DIM);
        icon.draw(painter, pos2(rect.left() + 14.0, middle), DIM);
        let left = rect.left() + 27.0;
        let room = right - left - PADDING;
        let weight = match self.bold {
            true => Weight::Semi,
            false => Weight::Medium,
        };
        let name = widgets::line(ui, self.text, self.size.text(), weight, INK, room);
        let at = pos2(left, middle - name.size().y / 2.0);
        painter.galley(at, name, INK);
        response
    }
}
