//! How studies that are on other nodes look beside those that are here: on the line of time and
//! in the history. They have a ring instead of a dot, and the name of their node.

use super::on_demand::Distant;
use super::widgets::{button, warn};
use crate::browser::date;
use crate::feature::{Command, Kind, Request};
use crate::look::widgets::Moment;
use crate::look::{self, DIM, INK, WARN, Weight};
use crate::tasks::Services;
use crate::theme;
use eframe::egui::{
    self, Align2, Area, Frame, Id, Margin, Order, Pos2, Rect, Response, RichText, Role, Sense,
    Stroke, Ui, Vec2, WidgetInfo, pos2, vec2,
};

/// A study of the patient, by its place in one of the two lists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    Here(usize),
    Away(usize),
}

/// Both lists as one, by date and time. Both begin with the oldest.
pub fn merge(here: &[(&str, &str)], away: &[Distant]) -> Vec<Spot> {
    let mut out = Vec::with_capacity(here.len() + away.len());
    let mut next = away.iter().enumerate().peekable();
    for (i, when) in here.iter().enumerate() {
        while let Some((n, _)) = next.next_if(|(_, d)| (d.date.as_str(), d.time.as_str()) < *when) {
            out.push(Spot::Away(n));
        }
        out.push(Spot::Here(i));
    }
    out.extend(next.map(|(n, _)| Spot::Away(n)));
    out
}

impl Distant {
    /// On the line of time.
    pub fn moment(&self, when: String, place: f32) -> Moment {
        let modality = self.modalities.join(" ");
        let more = match &self.transfer {
            Some((text, false)) => text.clone(),
            _ if self.doubts.is_empty() => self.node_name.clone(),
            _ => format!("{}, doubtful", self.node_name),
        };
        Moment {
            when,
            what: format!("{modality} {more}").trim().to_owned(),
            place,
            color: if self.doubts.is_empty() { INK } else { WARN },
            chosen: false,
            away: !self.here,
        }
    }

    fn title(&self) -> String {
        let text = self.description.trim();
        let name = if text.is_empty() { "unknown" } else { text };
        format!("{} {name}", self.modalities.join(" "))
    }

    /// Two lines, as those of the studies that are here.
    pub fn row(&self, ui: &mut Ui, high: f32) -> Response {
        let size = vec2(ui.available_width(), high);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let color = if self.doubts.is_empty() { INK } else { WARN };
        let (title, day) = (self.title(), date(&self.date));
        let place = match (&self.transfer, self.here) {
            (Some((text, _)), _) => text.clone(),
            (None, false) => format!("not here, {}", self.place()),
            (None, true) => format!("here, {}", self.place()),
        };
        let spoken = format!("History: {title}, {day}, {place}");
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 4.0, look::hovered());
        }
        let left = rect.left() + 12.0;
        let dot = pos2(left, rect.top() + 11.5);
        match self.here {
            true => ui.painter().circle_filled(dot, 3.5, color),
            false => ui
                .painter()
                .circle_stroke(dot, 3.5, Stroke::new(1.5, color)),
        };
        let room = rect.right() - left - 20.0;
        let line = |y: f32, words: &str, size, weight, color| {
            let words = look::widgets::line(ui, words, size, weight, color, room);
            ui.painter().galley(pos2(left + 10.0, y), words, color);
        };
        line(rect.top() + 3.0, &title, look::SMALL, Weight::Semi, DIM);
        // The words are not only for those who see the colour. The node is in the panel.
        let short = match (&self.transfer, self.doubts.is_empty()) {
            (Some((text, _)), _) => text.as_str(),
            (None, true) => "not here",
            (None, false) if self.here => "doubtful",
            (None, false) => "doubtful, not here",
        };
        let below = format!("{day}  {short}");
        let color = if self.doubts.is_empty() { DIM } else { WARN };
        line(rect.top() + high / 2.0, &below, 12.0, Weight::Medium, color);
        response
    }
}

fn panel_id() -> Id {
    Id::unique("study on another node")
}

/// Says more about one of them, beside the pointer.
pub fn choose(ui: &Ui, study: &Distant) {
    let at = ui.input(|i| i.pointer.interact_pos());
    let at = at.unwrap_or(ui.max_rect().left_bottom());
    show(ui.ctx(), study, at + vec2(0.0, 14.0));
}

/// The same at a given place.
pub fn show(ctx: &egui::Context, study: &Distant, at: Pos2) {
    let chosen = (study.uid.clone(), at, ctx.cumulative_pass_nr());
    ctx.data_mut(|d| d.insert_temp(panel_id(), chosen));
}

pub fn fetch(study: &Distant, services: Services) {
    let command = Command::FetchDistant(study.uid.clone());
    services.ask(Request::To(Kind::Pacs, command));
}

/// The panel about the one that was clicked, if any.
pub fn panel(ui: &Ui, all: &[Distant], services: Services) {
    let id = panel_id();
    let Some((uid, at, since)) = ui.data(|d| d.get_temp::<(String, Pos2, u64)>(id)) else {
        return;
    };
    let close = || ui.data_mut(|d| d.remove_temp::<(String, Pos2, u64)>(id));
    let Some(study) = all.iter().find(|s| s.uid == uid) else {
        close();
        return;
    };
    let mut done = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let area =
        Area::new(id)
            .order(Order::Foreground)
            .fixed_pos(at)
            .constrain(true)
            .show(ui.ctx(), |ui| {
                Frame::new()
                .fill(theme::PANEL)
                .stroke(Stroke::new(1.0, theme::LINE))
                .corner_radius(look::radius(14.0))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_max_width(320.0);
                    let title = RichText::new(study.title());
                    ui.label(title.font(look::text(look::BODY, Weight::Semi)).color(INK));
                    let images = match study.images {
                        Some(1) => ", 1 image".into(),
                        Some(n) => format!(", {n} images"),
                        None => String::new(),
                    };
                    let day = date(&study.date);
                    ui.colored_label(DIM, format!("{day}, on {}{images}", study.node_name));
                    ui.label(match study.here {
                        true => "The library has it, but perhaps for another patient.",
                        false => "Not in this library yet.",
                    });
                    if let Some(doubt) = study.doubt() {
                        warn(ui, &doubt);
                        if !study.here {
                            warn(
                                ui,
                                "It is not joined with this patient: the library sorts it in by \
                                 its own data.",
                            );
                        }
                    }
                    if let Some((text, problem)) = &study.transfer {
                        let color = if *problem { theme::ERROR } else { theme::ACCENT };
                        ui.colored_label(color, text);
                    }
                    ui.add_space(4.0);
                    let open = match study.here {
                        true => "Compare and open…",
                        false => "Retrieve and open",
                    };
                    if button(ui, open, true).clicked() {
                        fetch(study, services);
                        done = true;
                    }
                });
            });
    let outside = area.response.clicked_elsewhere();
    if done || (outside && ui.ctx().cumulative_pass_nr() > since + 1) {
        close();
    }
}

/// What the search for them says, in small letters at the lower edge of `rect`.
pub fn note(ui: &Ui, rect: Rect, note: Option<&(String, bool)>) {
    if let Some((text, problem)) = note {
        let color = if *problem { WARN } else { DIM };
        let words = look::widgets::line(ui, text, 11.0, Weight::Medium, color, rect.width());
        let at = Align2::LEFT_BOTTOM.align_size_within_rect(words.size(), rect);
        ui.painter()
            .galley(at.min + Vec2::new(4.0, 0.0), words, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_pacs::NodeId;

    fn away(date: &str, time: &str) -> Distant {
        Distant {
            node: NodeId(1),
            node_name: "Archive".into(),
            uid: format!("1.2.{date}"),
            date: date.into(),
            time: time.into(),
            modalities: vec!["CT".into()],
            description: "Chest".into(),
            images: Some(3),
            here: false,
            doubts: Vec::new(),
            transfer: None,
        }
    }

    #[test]
    fn studies_from_here_and_there_are_in_order() {
        use Spot::{Away, Here};
        let here = [("20200101", "0900"), ("20210101", ""), ("20210101", "10")];
        let far = [
            away("20190101", ""),
            away("20200101", "1000"),
            away("20210101", ""),
            away("20220101", ""),
        ];
        let wanted = [
            Away(0),
            Here(0),
            Away(1),
            Here(1),
            Away(2),
            Here(2),
            Away(3),
        ];
        assert_eq!(merge(&here, &far), wanted);
        assert_eq!(merge(&[], &far[..1]), [Away(0)]);
        assert_eq!(merge(&here[..1], &[]), [Here(0)]);
    }

    #[test]
    fn a_doubtful_study_says_so_everywhere() {
        let mut study = away("20200101", "");
        assert_eq!(study.moment("2020".into(), 0.0).what, "CT Archive");
        assert_eq!(study.doubt(), None);
        study.doubts = vec!["another name"];
        assert_eq!(study.place(), "on Archive, doubtful");
        assert!(study.moment("2020".into(), 0.0).what.ends_with("doubtful"));
        assert!(study.doubt().unwrap().contains("another name"));
        let moment = study.moment(String::new(), 0.0);
        assert_eq!((moment.color, moment.away), (WARN, true));
        study.here = true;
        assert!(!study.moment(String::new(), 0.0).away);
    }
}
