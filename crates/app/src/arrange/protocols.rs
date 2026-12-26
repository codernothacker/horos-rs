//! The tab where hanging protocols are edited. Changes count at once, for studies that are
//! opened after them.

use super::page::{card, small, whole};
use crate::look;
use crate::pacs::widgets::{Answered, button, field, hint, named, question, title, warn};
use crate::theme;
use eframe::egui::{
    self, Color32, DragValue, Rect, RichText, Sense, StrokeKind, TextEdit, Ui, Vec2, pos2, vec2,
};
use viewer_engine::{
    Grid, HangingProtocol, LayoutRule, MOST_ROWS, MOST_SERIES, OpeningWindow, Previous, SeriesRule,
    usual_presets,
};

/// Those that Horos has protocols for.
const MODALITIES: [&str; 13] = [
    "CR", "CT", "DX", "ES", "MG", "MR", "NM", "OT", "PT", "RF", "SC", "US", "XA",
];
/// More are of no use, and the file stays small.
const MOST: usize = 200;

#[derive(Default)]
pub struct Editor {
    /// Index in the list.
    chosen: usize,
    asks: Asks,
}

#[derive(Default, PartialEq)]
enum Asks {
    #[default]
    Nothing,
    Delete,
    Usual,
}

impl Editor {
    /// Whether something was changed.
    pub fn ui(&mut self, ui: &mut Ui, all: &mut Vec<HangingProtocol>) -> bool {
        let before = all.clone();
        whole(ui, |ui| {
            // Beside each other only where both have room.
            if ui.available_width() >= 760.0 {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(280.0);
                        self.list(ui, all);
                    });
                    ui.vertical(|ui| self.chosen(ui, all));
                });
            } else {
                self.list(ui, all);
                self.chosen(ui, all);
            }
        });
        *all != before
    }

    fn list(&mut self, ui: &mut Ui, all: &mut Vec<HangingProtocol>) {
        card(ui, |ui| {
            title(ui, "Hanging Protocols");
            hint(
                ui,
                "How a study opens. The one that fits best is used: with a matching description \
                 first, then the one that names more modalities, then the upper one.",
            );
            self.chosen = self.chosen.min(all.len().saturating_sub(1));
            for (i, protocol) in all.iter().enumerate() {
                let on = i == self.chosen;
                let text = match protocol.name.trim() {
                    "" => "Without a name",
                    name => name,
                };
                let wide = vec2(ui.available_width(), 0.0);
                let about = match protocol.modalities.is_empty() {
                    true => "all".to_owned(),
                    false => protocol.modalities.join("+"),
                };
                // Two with the same name are told apart by what they do.
                let about = match protocol.layout {
                    LayoutRule::Grid(g) => format!("{about}  {} x {}", g.rows(), g.columns()),
                    _ => about,
                };
                let line = egui::Button::selectable(on, text)
                    .shortcut_text(about)
                    .truncate()
                    .min_size(wide);
                ui.push_id(i, |ui| {
                    if ui.add(line).clicked() {
                        self.chosen = i;
                        self.asks = Asks::Nothing;
                    }
                });
            }
            if all.is_empty() {
                hint(ui, "There is none. Studies open with one series.");
            }
            let (at, some) = (self.chosen, !all.is_empty());
            ui.horizontal_wrapped(|ui| {
                if button(ui, "New", all.len() < MOST).clicked() {
                    all.push(HangingProtocol::named("New protocol"));
                    self.chosen = all.len() - 1;
                }
                if button(ui, "Duplicate", some && all.len() < MOST).clicked() {
                    let mut copy = all[at].clone();
                    copy.name += " copy";
                    all.insert(at + 1, copy);
                    self.chosen = at + 1;
                }
                if small(ui, "Up", "Move protocol up", at > 0) {
                    all.swap(at, at - 1);
                    self.chosen = at - 1;
                }
                if small(ui, "Down", "Move protocol down", at + 1 < all.len()) {
                    all.swap(at, at + 1);
                    self.chosen = at + 1;
                }
                if button(ui, "Delete\u{2026}", some).clicked() {
                    self.asks = Asks::Delete;
                }
                if button(
                    ui,
                    "Usual Ones\u{2026}",
                    *all != HangingProtocol::defaults(),
                )
                .clicked()
                {
                    self.asks = Asks::Usual;
                }
            });
            let (text, yes) = match self.asks {
                Asks::Nothing => return,
                Asks::Delete => ("Delete the chosen protocol?", "Delete Protocol"),
                Asks::Usual => (
                    "Replace all protocols by those that the program came with?",
                    "Replace All",
                ),
            };
            match question(ui, text, yes) {
                Answered::NotYet => return,
                Answered::No => {}
                Answered::Yes if self.asks == Asks::Usual => *all = HangingProtocol::defaults(),
                Answered::Yes => {
                    if self.chosen < all.len() {
                        all.remove(self.chosen);
                    }
                }
            }
            self.asks = Asks::Nothing;
        });
    }

    fn chosen(&mut self, ui: &mut Ui, all: &mut [HangingProtocol]) {
        let at = self.chosen;
        let Some(protocol) = all.get_mut(at) else {
            return;
        };
        ui.push_id(("protocol", at), |ui| {
            card(ui, |ui| which(ui, protocol));
            card(ui, |ui| layout(ui, protocol));
            card(ui, |ui| order(ui, protocol));
            card(ui, |ui| begin(ui, protocol));
        });
    }
}

/// Words with commas between them. While somebody types, the text stays as it is typed.
fn words(ui: &mut Ui, name: &str, words: &mut Vec<String>, width: f32, example: &str) {
    let id = ui.scope_id().with(("words", name));
    let known = words.join(", ");
    let typed: Option<String> = ui.data(|d| d.get_temp(id));
    let mut text = typed.unwrap_or_else(|| known.clone());
    let field = TextEdit::singleline(&mut text)
        .id(id.with("field"))
        .hint_text(RichText::new(example).color(theme::DIM.gamma_multiply(0.6)))
        .desired_width(width);
    let response = ui.add(field);
    let about = response.clone();
    about.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(true, &known, &text, example);
        info.label = Some(name.to_owned());
        info
    });
    if response.changed() {
        let all = text.split(',').map(|w| w.trim().to_owned());
        *words = all.filter(|w| !w.is_empty()).collect();
    }
    let typing = response.has_focus();
    ui.data_mut(|d| {
        if typing {
            d.insert_temp(id, text);
        } else {
            d.remove::<String>(id);
        }
    });
}

fn which(ui: &mut Ui, p: &mut HangingProtocol) {
    title(ui, "Which studies");
    field(ui, "Name", &mut p.name, 300.0, "");
    named(
        ui,
        "All of these are in the study; none means every study",
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                let own = p
                    .modalities
                    .iter()
                    .filter(|m| !MODALITIES.contains(&m.as_str()));
                let own: Vec<String> = own.cloned().collect();
                for modality in MODALITIES.iter().map(|m| (*m).to_owned()).chain(own) {
                    let at = p.modalities.iter().position(|m| *m == modality);
                    if ui.selectable_label(at.is_some(), &modality).clicked() {
                        match at {
                            Some(at) => drop(p.modalities.remove(at)),
                            None => p.modalities.push(modality),
                        }
                    }
                }
            });
        },
    );
    if let [first, _, ..] = p.modalities.as_slice() {
        hint(
            ui,
            &format!("{first} was chosen first, and has the window below."),
        );
    }
    named(
        ui,
        "One of these texts is in the description of the study",
        |ui| {
            let example = "any description; for example: chest, thorax";
            words(
                ui,
                "Study descriptions",
                &mut p.descriptions,
                420.0,
                example,
            );
        },
    );
}

fn rows_and_columns(ui: &mut Ui, name: &str, grid: Grid) -> Grid {
    let (mut rows, mut columns) = (grid.rows(), grid.columns());
    ui.horizontal(|ui| {
        for (what, n) in [("rows", &mut rows), ("columns", &mut columns)] {
            let field = DragValue::new(n).range(1..=MOST_ROWS).speed(0.05);
            let field = ui.add(field);
            let known = format!("{name}: {what}");
            let value = f64::from(*n);
            field.widget_info(|| {
                let mut info = egui::WidgetInfo::drag_value(true, value);
                info.label = Some(known.clone());
                info
            });
            ui.label(what);
        }
    });
    Grid::new(rows, columns)
}

fn layout(ui: &mut Ui, p: &mut HangingProtocol) {
    title(ui, "Windows");
    ui.horizontal_wrapped(|ui| {
        ui.vertical(|ui| {
            let mut all = matches!(p.layout, LayoutRule::AllSeries { .. });
            ui.horizontal(|ui| {
                ui.radio_value(&mut all, false, "Rows and columns");
                ui.radio_value(&mut all, true, "One window for each series");
            });
            p.layout = match (p.layout, all) {
                (LayoutRule::Grid(grid), false) => {
                    LayoutRule::Grid(rows_and_columns(ui, "Windows", grid))
                }
                (LayoutRule::AllSeries { .. }, false) => LayoutRule::Grid(Grid::default()),
                (LayoutRule::Grid(_), true) => LayoutRule::AllSeries { max: 4 },
                (LayoutRule::AllSeries { mut max }, true) => {
                    ui.horizontal(|ui| {
                        ui.label("up to");
                        ui.add(DragValue::new(&mut max).range(1..=MOST_SERIES).speed(0.05));
                        ui.label("windows");
                    });
                    LayoutRule::AllSeries { max }
                }
            };
            ui.label("Images side by side in each window");
            let tiling = rows_and_columns(ui, "Images", p.tiling);
            if tiling != p.tiling {
                p.tiling = tiling;
                for rule in &mut p.series {
                    rule.tiling = tiling;
                }
            }
            ui.add_enabled_ui(!p.series.is_empty(), |ui| {
                let text = "Keep the place of a series that is not there empty";
                ui.checkbox(&mut p.keep_empty, text);
            });
            let text = "Show series again when there are fewer than windows";
            ui.checkbox(&mut p.repeat, text);
        });
        preview(ui, p);
    });
}

/// The windows with their images, and which of the rules each one is for.
fn preview(ui: &mut Ui, p: &HangingProtocol) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(192.0, 120.0), Sense::hover());
    response.on_hover_text("How the windows are placed");
    let grid = match p.layout {
        LayoutRule::Grid(grid) => grid,
        LayoutRule::AllSeries { max } => Grid::for_count(max as usize, 1.6),
    };
    let cells = |rect: Rect, grid: Grid, gap: f32| {
        let (rows, columns) = (grid.rows(), grid.columns());
        let size = vec2(
            (rect.width() - gap * (columns - 1) as f32) / columns as f32,
            (rect.height() - gap * (rows - 1) as f32) / rows as f32,
        );
        (0..rows).flat_map(move |r| {
            (0..columns).map(move |c| {
                let at = vec2(c as f32 * (size.x + gap), r as f32 * (size.y + gap));
                Rect::from_min_size(rect.min + at, size)
            })
        })
    };
    let line = egui::Stroke::new(1.0, Color32::from_white_alpha(0x30));
    for (i, window) in cells(rect, grid, 3.0).enumerate() {
        ui.painter().rect_filled(window, 2.0, Color32::BLACK);
        ui.painter()
            .rect_stroke(window, 2.0, line, StrokeKind::Inside);
        let tiling = p.series.get(i).map_or(p.tiling, |r| r.tiling);
        if tiling.cells() > 1 && window.height() / tiling.rows() as f32 > 4.0 {
            for image in cells(window.shrink(2.0), tiling, 1.0) {
                let fill = Color32::from_white_alpha(0x18);
                ui.painter().rect_filled(image, 0.0, fill);
            }
        }
        if window.height() > 12.0 {
            ui.painter().text(
                pos2(window.center().x, window.center().y),
                egui::Align2::CENTER_CENTER,
                (i + 1).to_string(),
                look::text(look::SMALL, look::Weight::Medium),
                look::INK,
            );
        }
    }
}

fn order(ui: &mut Ui, p: &mut HangingProtocol) {
    title(ui, "Order of the series");
    hint(
        ui,
        "Each line fills one window with the first series that fits. The other series follow by \
         their numbers. A series fits when all texts are in its description, and none of the \
         texts after \u{201c}not\u{201d}.",
    );
    let count = p.series.len();
    let mut change = None;
    for (i, rule) in p.series.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{}.", i + 1)).color(theme::DIM));
                let now = rule.modality.clone().unwrap_or_else(|| "Any".into());
                ui.menu_button(&now, |ui| {
                    if ui
                        .selectable_label(rule.modality.is_none(), "Any")
                        .clicked()
                    {
                        rule.modality = None;
                        ui.close();
                    }
                    for modality in MODALITIES {
                        let on = rule.modality.as_deref() == Some(modality);
                        if ui.selectable_label(on, modality).clicked() {
                            rule.modality = Some(modality.into());
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("Modality of the series");
                let example = "any description";
                words(ui, "Series with", &mut rule.description, 170.0, example);
                ui.label("not");
                words(ui, "Series without", &mut rule.not_description, 130.0, "");
                if small(ui, "Up", "Move series up", i > 0) {
                    change = Some((i, Some(i.saturating_sub(1))));
                }
                if small(ui, "Down", "Move series down", i + 1 < count) {
                    change = Some((i, Some(i + 1)));
                }
                if small(ui, "\u{d7}", "Remove series", true) {
                    change = Some((i, None));
                }
            });
        });
    }
    match change {
        Some((i, Some(other))) => p.series.swap(i, other),
        Some((i, None)) => drop(p.series.remove(i)),
        None => {}
    }
    if button(ui, "Add a Series", count < 64).clicked() {
        p.series.push(SeriesRule {
            tiling: p.tiling,
            ..SeriesRule::default()
        });
    }
    if let LayoutRule::Grid(grid) = p.layout
        && p.series.len() > grid.cells()
    {
        warn(
            ui,
            "There are more lines than windows. The last ones do nothing.",
        );
    }
}

fn begin(ui: &mut Ui, p: &mut HangingProtocol) {
    title(ui, "How it begins");
    let first = p.modalities.first().cloned();
    let pet = first.as_deref() == Some("PT");
    named(ui, "Window level and width", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut p.window, OpeningWindow::OfTheFile, "Of the file");
            ui.radio_value(&mut p.window, OpeningWindow::FullDynamic, "Full Dynamic");
            let own = matches!(p.window, OpeningWindow::Values { .. });
            if ui.radio(own, "These values").clicked() && !own {
                let (center, width) = if pet { (3.0, 6.0) } else { (40.0, 350.0) };
                p.window = OpeningWindow::Values { center, width };
            }
            if let OpeningWindow::Values { center, width } = &mut p.window {
                let speed = if pet { 0.05 } else { 1.0 };
                let least = if pet { 0.01 } else { 1.0 };
                ui.label("WL");
                ui.add(DragValue::new(center).range(-1e6..=1e6).speed(speed));
                ui.label("WW");
                ui.add(DragValue::new(width).range(least..=1e6).speed(speed));
                if pet {
                    ui.label("SUV");
                }
                // For PET these are in SUV already.
                let presets = usual_presets(first.as_deref().unwrap_or(""), Some(1.0));
                if !presets.is_empty() {
                    ui.menu_button("Usual Windows", |ui| {
                        for preset in presets {
                            let text =
                                format!("{}   {} / {}", preset.name, preset.center, preset.width);
                            if ui.button(text).clicked() {
                                (*center, *width) = (preset.center, preset.width);
                                ui.close();
                            }
                        }
                    });
                }
            }
        });
    });
    for (name, value) in [
        ("Series scroll together", &mut p.sync),
        ("Window, zoom and pan go to all series", &mut p.propagate),
    ] {
        ui.push_id(name, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{name}:"));
                ui.radio_value(value, None, "as it was");
                ui.radio_value(value, Some(true), "on");
                ui.radio_value(value, Some(false), "off");
            });
        });
    }
    let mut beside = p.previous.is_some();
    let text = "Open the previous study of the patient beside it";
    if ui.checkbox(&mut beside, text).changed() {
        p.previous = beside.then_some(Previous {
            same_modality: true,
            same_description: false,
        });
    }
    if let Some(previous) = &mut p.previous {
        ui.indent("previous", |ui| {
            ui.checkbox(&mut previous.same_modality, "Only with the same modality");
            ui.checkbox(
                &mut previous.same_description,
                "Only with the same description",
            );
        });
    }
}
