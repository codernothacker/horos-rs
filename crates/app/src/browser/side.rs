//! The left side: albums, sources, and what goes on.

use super::albums::DraggedStudies;
use super::split::{self, PADDING, ROW, divider, part};
use super::{Browser, BrowserContext, Request};
use crate::feature::{self, Command, FeatureTab, Kind};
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
const ACTIVITY_ROW: f32 = 40.0;

impl Browser {
    pub(super) fn side(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, theme::WELL);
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
                    };
                    let shown = row.ui(ui, 0, &super::icons::Drive);
                    if shown.clicked() {
                        self.show_album(None);
                    }
                    shown.on_hover_text("The library on this computer");
                    for (i, source) in cx.sources.clone().iter().enumerate() {
                        self.node_row(ui, i as u32 + 1, source, cx);
                    }
                });
        });
    }

    fn node_row(&mut self, ui: &mut Ui, line: u32, source: &Source, cx: &mut BrowserContext) {
        let row = Row {
            text: &source.name,
            spoken: format!("Node {}", source.name),
            count: None,
            on: false,
            bold: false,
        };
        let shown = row.ui(ui, line, &super::icons::Node);
        if shown.dnd_hover_payload::<DraggedStudies>().is_some() {
            let color = if source.for_send {
                theme::ACCENT
            } else {
                theme::LINE
            };
            let stroke = Stroke::new(1.0, color);
            let painter = ui.painter();
            painter.rect_stroke(shown.rect, 0.0, stroke, StrokeKind::Inside);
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
        if shown.clicked() {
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
                for (i, activity) in cx.activity.iter().enumerate() {
                    activity_row(ui, i as u32, activity, cx);
                }
            });
    });
}

pub(super) fn activity_row(ui: &mut Ui, line: u32, activity: &Activity, cx: &BrowserContext) {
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
    let painter = ui.painter();
    if let Some(color) = split::stripe(line) {
        painter.rect_filled(rect, 0.0, color);
    }
    let inner = rect.shrink2(vec2(PADDING, 4.0));
    for (y, text, color) in [(0.0, title, theme::TEXT), (14.0, detail, theme::DIM)] {
        let galley = theme::line(ui, text.as_str(), theme::SMALL, color, inner.width());
        painter.galley(inner.min + vec2(0.0, y), galley, color);
    }
    let bar = Rect::from_min_size(
        pos2(inner.left(), inner.bottom() - 3.0),
        vec2(inner.width(), 3.0),
    );
    painter.rect_filled(bar, 1.5, theme::RAISED);
    if let Some(part) = part {
        let done = vec2(bar.width() * part.clamp(0.0, 1.0), bar.height());
        painter.rect_filled(Rect::from_min_size(bar.min, done), 1.5, theme::ACCENT);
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
}

impl Row<'_> {
    pub fn ui(self, ui: &mut Ui, line: u32, icon: &dyn Symbol) -> egui::Response {
        let size = vec2(ui.available_width(), ROW);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, self.on, &self.spoken));
        let fill = match () {
            _ if self.on => Some(theme::SELECTED),
            _ if response.hovered() => Some(theme::RAISED),
            _ => split::stripe(line),
        };
        let painter = ui.painter();
        if let Some(fill) = fill {
            painter.rect_filled(rect, 0.0, fill);
        }
        if response.has_focus() {
            let stroke = Stroke::new(1.0, theme::ACCENT);
            painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
        }
        let middle = rect.center().y;
        let number = self.count.map(|n| n.to_string()).unwrap_or_default();
        let number = theme::line(ui, number, theme::SMALL, theme::DIM, 60.0);
        let right = rect.right() - PADDING - number.size().x;
        let at = pos2(right, middle - number.size().y / 2.0);
        painter.galley(at, number, theme::DIM);
        icon.draw(painter, pos2(rect.left() + 14.0, middle), theme::DIM);
        let left = rect.left() + 27.0;
        let room = right - left - PADDING;
        let name = if self.bold {
            theme::bold_line(ui, self.text, theme::SMALL, theme::TEXT, room)
        } else {
            theme::line(ui, self.text, theme::SMALL, theme::TEXT, room)
        };
        let at = pos2(left, middle - name.size().y / 2.0);
        painter.galley(at, name, theme::TEXT);
        response
    }
}
