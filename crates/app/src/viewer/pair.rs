//! Two studies that are compared: one follows the other, and both say what connects them.

use super::link::{Changed, Marks};
use super::{Content, State, StudyView, Tile, ViewContext, ViewId, ViewRequest, settings_menu};
use crate::browser::date;
use crate::theme;
use eframe::egui::{self, Button, Role, Ui, WidgetInfo};
use serde::{Deserialize, Serialize};
use viewer_engine::{
    Command, HandMatch, PairSettings, Place, Refusal, Relation, SyncPeer, check_size, follow_pair,
    pair_lines,
};
use viewer_library::{PatientDifference, SeriesId, StudyId, StudyRow};

/// How many earlier studies are offered.
const EARLIER: usize = 8;

/// Two open studies that the user has linked. A study is in one pair at most.
pub struct Pair {
    pub views: [ViewId; 2],
    /// The one that the user moved last. The other one follows, and shows where this one is.
    leader: usize,
    hand: Option<Hand>,
    /// What speaks against one patient. None until both studies are read.
    difference: Option<PatientDifference>,
    /// The differences that the user has seen, and has linked the studies all the same.
    accepted: PatientDifference,
    /// The other study takes over everything at once, not only the next change.
    begin: bool,
}

/// Two images that the user has declared to show the same place.
struct Hand {
    /// From the first view to the second.
    matched: HandMatch,
    series: [SeriesId; 2],
    /// The match also holds for the other series of these. None until they are known.
    frames: [Option<String>; 2],
}

/// A pair in a file. Without names and UIDs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPair {
    /// Indices in the list of open studies.
    pub studies: [usize; 2],
    /// Both are to be seen in the main window.
    pub beside: bool,
    leader: usize,
    /// ID, name and birth date.
    accepted: [bool; 3],
    matched: Option<SavedMatch>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct SavedMatch {
    series: [i64; 2],
    points: [[f64; 3]; 2],
    normals: [[f64; 3]; 2],
}

impl Pair {
    /// The second one follows the first at once.
    pub fn new(first: ViewId, second: ViewId) -> Self {
        Self {
            views: [first, second],
            leader: 0,
            hand: None,
            difference: None,
            accepted: PatientDifference::default(),
            begin: true,
        }
    }

    pub fn has(&self, view: ViewId) -> bool {
        self.views.contains(&view)
    }

    fn side(&self, view: ViewId) -> usize {
        usize::from(self.views[1] == view)
    }

    pub fn other(&self, view: ViewId) -> ViewId {
        self.views[1 - self.side(view)]
    }

    /// Nothing follows before the user has agreed to link different patients.
    fn active(&self) -> bool {
        self.difference.is_some_and(|d| d.is_within(self.accepted))
    }

    /// The images that both studies show now are at the same place of the body.
    fn match_images(
        &mut self,
        side: usize,
        mine: &Content,
        other: &Content,
    ) -> Result<(), Refusal> {
        let found = matched(mine, other)?;
        let (sides, matched) = match side {
            0 => ([mine, other], found),
            _ => ([other, mine], found.reversed()),
        };
        self.hand = Some(Hand {
            matched,
            series: sides.map(|c| c.row.id),
            frames: sides.map(|c| c.geometry().frame_of_reference_uid.clone()),
        });
        self.begin = true;
        Ok(())
    }

    /// For `--flow`, as the buttons in the bar.
    pub fn match_shown(&mut self, views: [&StudyView; 2]) -> Result<(), String> {
        let [Some(a), Some(b)] = views.map(StudyView::active) else {
            return Err("no open series".into());
        };
        self.match_images(0, a, b).map_err(|e| e.to_string())
    }

    /// For `--flow`, as the buttons in the bar.
    pub fn accept(&mut self) {
        self.accepted = self.difference.unwrap_or_default();
    }

    /// In mm, as the second study shows it.
    #[cfg(test)]
    pub fn offset(&self) -> Option<f64> {
        self.hand.as_ref().map(|h| h.matched.offset())
    }

    pub fn save(&self, studies: [usize; 2], beside: bool) -> SavedPair {
        let d = self.accepted;
        SavedPair {
            studies,
            beside,
            leader: self.leader,
            accepted: [d.id, d.name, d.birth_date],
            matched: self.hand.as_ref().map(|h| {
                let places = h.matched.places();
                SavedMatch {
                    series: h.series.map(|s| s.0),
                    points: places.map(|p| p.point),
                    normals: places.map(|p| p.normal),
                }
            }),
        }
    }

    pub fn restored(views: [ViewId; 2], saved: &SavedPair) -> Self {
        let [id, name, birth_date] = saved.accepted;
        let hand = saved.matched.as_ref().and_then(|m| {
            let place = |i: usize| Place {
                point: m.points[i],
                normal: m.normals[i],
            };
            Some(Hand {
                matched: HandMatch::of_places(place(0), place(1)).ok()?,
                series: m.series.map(SeriesId),
                frames: [None, None],
            })
        });
        Self {
            leader: saved.leader.min(1),
            hand,
            accepted: PatientDifference {
                id,
                name,
                birth_date,
            },
            begin: false,
            ..Self::new(views[0], views[1])
        }
    }
}

impl Hand {
    /// Whether the match says something about a series of this side.
    fn covers(&self, side: usize, content: &Content) -> bool {
        content.row.id == self.series[side]
            || (self.frames[side].is_some()
                && self.frames[side] == content.geometry().frame_of_reference_uid)
    }
}

/// The pair of a view, for drawing it.
pub struct Partner<'a> {
    pub pair: &'a mut Pair,
    pub view: &'a StudyView,
    side: usize,
}

impl<'a> Partner<'a> {
    pub fn new(pair: &'a mut Pair, of: &StudyView, view: &'a StudyView) -> Self {
        let side = pair.side(of.id);
        if let (Some(a), Some(b)) = (&of.row, &view.row) {
            pair.difference = Some(PatientDifference::between(a, b));
        }
        Self { pair, view, side }
    }

    fn follows(&self) -> bool {
        self.pair.active() && self.pair.leader != self.side
    }

    /// Between a series of the study at `from` and one of the other study.
    fn relation(
        &self,
        from: usize,
        source: &Content,
        target: &Content,
    ) -> Result<Relation, Refusal> {
        let hand = self.pair.hand.as_ref();
        let hand = hand.filter(|h| h.covers(from, source) && h.covers(1 - from, target));
        let hand = hand.map(|h| match from {
            0 => h.matched,
            _ => h.matched.reversed(),
        });
        Relation::between(&source.geometry(), &target.geometry(), hand)
    }
}

/// What a view needs for its pair from one frame to the next.
#[derive(Default)]
pub(super) struct Pairing {
    /// What the user changed in which tile, until the other study has followed.
    told: Vec<Follow>,
    /// To be done when the positions of both series are known, and for which tile.
    waiting: Vec<(usize, Follow)>,
    /// The user has clicked an image.
    pub touched: bool,
    /// The comparison begins, and nothing says yet which images belong together.
    begins: bool,
    /// Screen pixels per point.
    density: f64,
    /// What the bar says.
    status: Option<Status>,
    earlier: Earlier,
}

/// A tile of the other study, by its place and series, and in what it is to be followed.
#[derive(Clone, Copy)]
struct Follow {
    tile: usize,
    series: SeriesId,
    changed: Changed,
}

/// The list of earlier studies in the menu.
#[derive(Default)]
enum Earlier {
    #[default]
    Closed,
    /// The number of the request.
    Reading(u64),
    Known(Result<Vec<StudyRow>, String>),
}

#[derive(Clone, Debug, PartialEq)]
struct Status {
    text: String,
    detail: String,
    /// By position in one frame of reference, and nothing is refused.
    good: bool,
}

impl Pairing {
    pub fn tell(&mut self, tile: usize, series: SeriesId, changed: Changed) {
        let same = |f: &Follow| (f.tile, f.series) == (tile, series);
        let before = self.told.iter().position(same);
        let before = before.map(|i| self.told.remove(i).changed);
        self.told.push(Follow {
            tile,
            series,
            changed: before.map_or(changed, |b| b.or(changed)),
        });
    }

    fn wait(&mut self, tile: usize, follow: Follow) {
        let same = |(t, f): &(usize, Follow)| *t == tile && f.tile == follow.tile;
        let before = self.waiting.iter().position(same);
        let before = before.map(|i| self.waiting.remove(i).1);
        let before = before.filter(|b| b.series == follow.series);
        let changed = before.map_or(follow.changed, |b| b.changed.or(follow.changed));
        self.waiting.push((tile, Follow { changed, ..follow }));
    }

    pub fn earlier_arrived(&mut self, request: u64, rows: Result<Vec<StudyRow>, String>) {
        if matches!(self.earlier, Earlier::Reading(r) if r == request) {
            self.earlier = Earlier::Known(rows);
        }
    }
}

/// What the user has allowed to follow.
fn switches(cx: &ViewContext) -> PairSettings {
    PairSettings {
        frame: cx.settings.pair_scroll,
        window: cx.settings.pair_window,
        zoom: cx.settings.pair_zoom,
    }
}

fn is_known(content: &Content) -> bool {
    content.is_placed() && content.header().is_some()
}

/// Why `to` does not follow `from` in what is linked.
fn refusals(
    relation: Result<Relation, Refusal>,
    from: &Content,
    to: &Content,
    on: PairSettings,
) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut add = |refusal: Option<Refusal>| {
        all.extend(refusal.map(|r| r.to_string()));
    };
    if on.frame {
        let (a, b) = (from.viewport.state().frame, to.viewport.state().frame);
        let found = relation.and_then(|r| r.frame(&from.geometry(), a, &to.geometry(), b));
        add(found.err());
    }
    if on.window && !from.same_unit(to) {
        add(Some(Refusal::DifferentUnit));
    }
    if on.zoom
        && let (Some(a), Some(b)) = (from.header(), to.header())
    {
        add(check_size(&a, &b).err());
    }
    all.dedup();
    all
}

/// Both words name a direction of the patient, along the largest part of the axis.
fn direction(axis: [f64; 3], positive: bool) -> &'static str {
    let names = [["left", "right"], ["back", "front"], ["head", "feet"]];
    let largest = (0..3).max_by(|a, b| axis[*a].abs().total_cmp(&axis[*b].abs()));
    names[largest.unwrap_or(2)][usize::from(!positive)]
}

impl StudyView {
    /// After [`Self::ui`]. Says whether the other study has to be drawn once more, because it
    /// was drawn before this one.
    pub fn pair_drawn(&mut self, pair: Option<&mut Pair>, other: Option<&mut StudyView>) -> bool {
        let touched = std::mem::take(&mut self.pairing.touched) || !self.pairing.told.is_empty();
        let (Some(pair), Some(other)) = (pair, other) else {
            self.pairing.told.clear();
            self.pairing.waiting.clear();
            self.pairing.status = None;
            return false;
        };
        if !pair.active() {
            self.pairing.told.clear();
            return false;
        }
        // This one has followed what the other one told.
        other.pairing.told.clear();
        let side = pair.side(self.id);
        let changed = touched || (pair.begin && pair.leader == side);
        if touched {
            pair.leader = side;
        }
        changed && other.drawn
    }

    /// Does what the user did to the other study.
    pub(super) fn follow_partner(&mut self, ui: &Ui, cx: &mut ViewContext) {
        self.pairing.density = ui.pixels_per_point().into();
        let on = switches(cx);
        let Some(partner) = &mut cx.pair else {
            return;
        };
        if !partner.pair.active() {
            return;
        }
        let (side, other) = (partner.side, partner.view);
        // After a new start of the program only the series are known.
        if let Some(hand) = &mut partner.pair.hand
            && hand.frames[side].is_none()
        {
            let mut contents = self.tiles.iter().filter_map(Tile::content);
            let matched = contents.find(|c| c.row.id == hand.series[side] && c.is_placed());
            hand.frames[side] = matched.and_then(|c| c.geometry().frame_of_reference_uid.clone());
        }
        let mut told = other.pairing.told.clone();
        if partner.follows() && std::mem::take(&mut partner.pair.begin) {
            self.pairing.begins = partner.pair.hand.is_none();
            told.extend(other.active().map(|c| Follow {
                tile: other.active,
                series: c.row.id,
                changed: Changed::ALL,
            }));
        }
        for follow in told {
            for i in 0..self.tiles.len() {
                self.pairing.wait(i, follow);
            }
        }
        let waiting = std::mem::take(&mut self.pairing.waiting);
        for (i, follow) in waiting {
            let source = other.tiles.get(follow.tile).and_then(Tile::content);
            let source = source.filter(|s| s.row.id == follow.series);
            // Nothing can be taken over from an image that cannot be shown.
            let Some(source) = source.filter(|s| !matches!(s.state(), State::Failed(_))) else {
                continue;
            };
            let target = match self.tiles.get(i) {
                Some(Tile::Open(target)) => target,
                // Its images are still being read.
                Some(Tile::Waiting(..)) => {
                    self.pairing.waiting.push((i, follow));
                    continue;
                }
                _ => continue,
            };
            let changed = PairSettings {
                // One that plays by itself goes on.
                frame: on.frame && follow.changed.frame && !target.playing(),
                window: on.window && follow.changed.window,
                zoom: on.zoom && follow.changed.view,
            };
            if changed == PairSettings::default() {
                continue;
            }
            let has_view = |c: &Content| c.viewport.view().is_some();
            let needs_image = changed.window || changed.zoom;
            if needs_image && matches!(target.state(), State::Failed(_)) {
                continue;
            }
            let ready = is_known(source)
                && is_known(target)
                && (!needs_image || (has_view(source) && has_view(target)));
            if !ready {
                self.pairing.waiting.push((i, follow));
                continue;
            }
            let relation = partner.relation(1 - side, source, target);
            let (from, to) = (source.geometry(), target.geometry());
            let (Some(from_header), Some(to_header)) = (source.header(), target.header()) else {
                continue;
            };
            let density = [other.pairing.density, self.pairing.density];
            let Some(target) = self.tiles[i].content_mut() else {
                continue;
            };
            let before = target.viewport.state().clone();
            // Refusals are shown by the bar and the marks for as long as they last.
            follow_pair(
                changed,
                relation,
                &source.viewport,
                SyncPeer {
                    geometry: &from,
                    header: &from_header,
                },
                &mut target.viewport,
                SyncPeer {
                    geometry: &to,
                    header: &to_header,
                },
                density,
            );
            if i == self.active && std::mem::take(&mut self.pairing.begins) {
                let unknown = relation == Err(Refusal::DifferentFrameOfReference);
                if unknown && on.frame && target.viewport.state().frame == 0 {
                    // No match, but about the same part of the body to begin with.
                    let frame = same_share(source, target);
                    target.viewport.apply(Command::GoTo(frame));
                }
            }
            target.changed_from(&before);
        }
    }

    /// What a tile shows of the active one of the other study.
    pub(super) fn partner_marks(&self, tile: usize, marks: &mut Marks, cx: &ViewContext) {
        let Some(partner) = cx.pair.as_ref().filter(|p| p.follows()) else {
            return;
        };
        let (Some(of), Some(on)) = (partner.view.active(), self.tiles[tile].content()) else {
            return;
        };
        if !is_known(of) || !is_known(on) {
            return;
        }
        let relation = partner.relation(1 - partner.side, of, on);
        // The bar says it for the active tile.
        if tile != self.active && marks.refused.is_none() {
            let reasons = refusals(relation, of, on, switches(cx));
            if !reasons.is_empty() {
                marks.refused = Some(format!("Other study not linked: {}", reasons.join("; ")));
            }
        }
        let settings = &cx.settings;
        if relation != Ok(Relation::Position) || !settings.reference_lines || !settings.annotations
        {
            return;
        }
        let (from, to) = (of.geometry(), on.geometry());
        let shown = of.shown().map_or(of.viewport.state().frame, |s| s.0);
        let mut found = Vec::new();
        for (cell, frame) in on.frames_on_screen() {
            if let Ok(lines) = pair_lines(&to, frame, &from, shown) {
                let ends = [lines.first, lines.last].into_iter().flatten();
                let ends = ends.filter(|_| settings.reference_ends);
                found.extend(ends.map(|l| (cell, l, false)));
                found.extend(lines.current.map(|l| (cell, l, true)));
            }
        }
        // Lines of two studies at once would leave open which is which.
        if !found.is_empty() {
            marks.lines = found;
        }
    }

    // The bar

    /// Between the active tiles of both studies.
    fn status(&self, cx: &ViewContext) -> Option<Status> {
        let partner = cx.pair.as_ref().filter(|p| p.pair.active())?;
        let warn = |text: &str, detail: &str| {
            Some(Status {
                text: text.into(),
                detail: detail.into(),
                good: false,
            })
        };
        let (Some(mine), Some(other)) = (self.active(), partner.view.active()) else {
            return warn("Not linked", "One of the studies shows no images");
        };
        if !is_known(mine) || !is_known(other) {
            return warn("Reading positions", "");
        }
        let on = switches(cx);
        let leader = partner.pair.leader;
        let (from, to) = if leader == partner.side {
            (mine, other)
        } else {
            (other, mine)
        };
        let relation = partner.relation(leader, from, to);
        let mut reasons = refusals(relation, from, to, on);
        let reason = |reasons: &[String]| match reasons {
            [] => String::new(),
            some => format!(". Does not follow: {}", some.join("; ")),
        };
        match relation {
            Ok(Relation::Hand(hand)) => {
                // As this study shows it.
                let hand = if leader == partner.side {
                    hand.reversed()
                } else {
                    hand
                };
                let offset = hand.offset();
                let mut text = format!("Matched by hand, offset {offset:+.1} mm");
                if !on.frame {
                    text += ", scrolling is not linked";
                }
                text += &reason(&reasons);
                let detail = format!(
                    "The images were matched by hand, and positions are not checked. The same \
                     place is {:.1} mm further towards the {} here than in the other study, along \
                     the normal of the images.",
                    offset.abs(),
                    direction(hand.axis(), offset >= 0.0)
                );
                warn(&text, &detail)
            }
            Ok(Relation::Position) => {
                let text = match on.frame {
                    true => "Linked by position",
                    false => "Scrolling is not linked",
                };
                Some(Status {
                    text: format!("{text}{}", reason(&reasons)),
                    detail: "Both studies have the same frame of reference".into(),
                    good: reasons.is_empty(),
                })
            }
            Err(refusal) => {
                let mut detail = "";
                if refusal == Refusal::DifferentFrameOfReference {
                    // A match would not help then.
                    if let Err(refusal) = matched(mine, other) {
                        reasons = vec![refusal.to_string()];
                    } else {
                        detail = "Show the same place in both studies, then press the button \
                                  \"Match these images\"";
                    }
                }
                if reasons.is_empty() {
                    reasons.push(refusal.to_string());
                }
                warn(&format!("Not linked: {}", reasons.join("; ")), detail)
            }
        }
    }

    /// Call after the tiles: the bar was drawn before the images changed.
    pub(super) fn check_status(&mut self, ui: &Ui, cx: &ViewContext) {
        let now = self.status(cx);
        if now != self.pairing.status {
            self.pairing.status = now;
            ui.ctx().request_repaint();
        }
    }

    /// What connects it with the other study. With `brief` only what one has to know. When it is
    /// `shared` it stands between both, and the dates are on the images.
    pub(super) fn pair_row(
        &mut self,
        ui: &mut Ui,
        brief: bool,
        shared: bool,
        cx: &mut ViewContext,
    ) {
        let Some(partner) = &mut cx.pair else {
            return;
        };
        if let (Some(mine), Some(other)) = (&self.row, &partner.view.row)
            && let Some(age) = age(mine, other)
            // Of which one the offset is.
            && (!shared || partner.pair.hand.is_some())
        {
            theme::chip(ui, age, theme::ACCENT);
        }
        let Some(difference) = partner.pair.difference else {
            ui.colored_label(theme::DIM, "Reading the other study");
            return;
        };
        if difference.any() {
            let parts = [
                (difference.id, "ID"),
                (difference.name, "name"),
                (difference.birth_date, "birth date"),
            ];
            let parts: Vec<&str> = parts.iter().filter(|p| p.0).map(|p| p.1).collect();
            let text = format!("Different patients? Not the same: {}", parts.join(", "));
            theme::chip(ui, &text, theme::ERROR)
                .on_hover_text("Compare the names on the images of both studies");
        }
        if !partner.pair.active() {
            if ui.button("Link all the same").clicked() {
                partner.pair.accept();
                // The other window shows the question too.
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            if ui.button("Do not link").clicked() {
                cx.requests.push(ViewRequest::EndLink);
            }
            return;
        }
        if let Some(status) = &self.pairing.status {
            let color = match status.good {
                true => theme::TEXT,
                false => theme::WARN,
            };
            // Two lines of it would take the place of the images in a small window.
            let small = !brief && ui.max_rect().width() < 520.0;
            let short = status.text.split_once(": ").filter(|_| small);
            let label = ui.colored_label(color, short.map_or(status.text.as_str(), |s| s.0));
            let enabled = ui.is_enabled();
            label.widget_info(|| WidgetInfo::labeled(Role::Label, enabled, &status.text));
            let mut more = vec![status.detail.as_str()];
            if short.is_some() {
                more.insert(0, &status.text);
            }
            more.retain(|t| !t.is_empty());
            if !more.is_empty() {
                label.on_hover_text(more.join("\n"));
            }
        }
        if !brief {
            self.match_button(ui, cx);
            self.pair_menu(ui, cx);
        }
    }

    fn match_button(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let Some(partner) = &mut cx.pair else {
            return;
        };
        let (Some(mine), Some(other)) = (self.active(), partner.view.active()) else {
            return;
        };
        if !is_known(mine) || !is_known(other) {
            return;
        }
        match partner.relation(partner.side, mine, other) {
            Ok(Relation::Hand(_)) => {
                let undo = ui.button("Undo the match");
                let hint = "The studies are scrolled one by one again, for example to match others";
                if undo.on_hover_text(hint).clicked() {
                    partner.pair.hand = None;
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                }
            }
            Err(Refusal::DifferentFrameOfReference) => {
                let found = matched(mine, other);
                let button = ui.add_enabled(found.is_ok(), Button::new("Match these images"));
                let hint = "Both images show the same place of the body. From here on the studies \
                            are scrolled together by distance. What is in the middle of both \
                            views counts as the same point for zoom and pan.";
                if button.on_hover_text(hint).clicked()
                    && partner.pair.match_images(partner.side, mine, other).is_ok()
                {
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                }
            }
            _ => {}
        }
    }

    fn pair_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let before = switches(cx);
        settings_menu(ui, "Together", |ui| {
            let s = &mut *cx.settings;
            ui.checkbox(&mut s.pair_scroll, "Scroll");
            ui.checkbox(&mut s.pair_zoom, "Zoom and pan, by real size");
            ui.checkbox(&mut s.pair_window, "Window");
            ui.separator();
            if ui.button("Side by side").clicked() {
                cx.requests.push(ViewRequest::Beside);
                ui.close();
            }
        });
        if theme::tool(ui, theme::Close, false, "End the link").clicked() {
            cx.requests.push(ViewRequest::EndLink);
        }
        if switches(cx) != before {
            cx.requests.push(ViewRequest::SaveSettings);
            if let Some(partner) = &mut cx.pair {
                partner.pair.begin = true;
            }
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    // The way to a pair

    /// Read again the next time: a study may have come in.
    pub(super) fn forget_earlier(&mut self) {
        self.pairing.earlier = Earlier::Closed;
    }

    /// For the menu of what is linked.
    pub(super) fn compare_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        if matches!(self.pairing.earlier, Earlier::Closed) {
            self.pairing.earlier = Earlier::Reading(self.read_earlier(cx.services));
        }
        ui.set_min_width(260.0);
        ui.colored_label(theme::DIM, "Open an earlier study beside this one");
        let mut wish = None;
        match &self.pairing.earlier {
            Earlier::Closed | Earlier::Reading(_) => {
                ui.label("Looking for earlier studies");
            }
            Earlier::Known(Err(e)) => {
                ui.colored_label(theme::ERROR, e);
            }
            Earlier::Known(Ok(rows)) => {
                for row in rows {
                    let text = earlier_entry(row, self.row.as_ref());
                    if ui.button(text).clicked() {
                        wish = Some(ViewRequest::OpenBeside(row.id));
                    }
                }
                if rows.is_empty() {
                    ui.label("None with this patient ID and modality");
                }
            }
        }
        if !cx.others.is_empty() {
            ui.separator();
            ui.colored_label(theme::DIM, "Link with an open study");
            for (id, title) in &cx.others {
                let on = cx.pair.as_ref().is_some_and(|p| p.view.id == *id);
                if ui.add_enabled(!on, Button::selectable(on, title)).clicked() {
                    wish = Some(ViewRequest::Link(*id));
                }
            }
        }
        if let Some(wish) = wish {
            cx.requests.push(wish);
            ui.close();
        }
    }

    fn read_earlier(&mut self, services: crate::tasks::Services) -> u64 {
        self.requests += 1;
        let (view, request, study): (_, _, StudyId) = (self.id, self.requests, self.study);
        let library = services.library.clone();
        services.tasks.query(move |bus| {
            let rows = library.earlier_studies(study, EARLIER);
            let rows = rows.map_err(|e| e.to_string());
            let answer = super::Answer::Earlier(request, rows);
            bus.send(crate::tasks::Message::View(view, answer));
        });
        request
    }

    /// For `--flow` and tests: what the bar says.
    pub fn pair_status(&self) -> Option<&str> {
        self.pairing.status.as_ref().map(|s| s.text.as_str())
    }

    /// For `--flow`: nothing waits for the other study.
    pub(super) fn pair_settled(&self) -> bool {
        self.pairing.waiting.is_empty()
    }
}

/// The image as far into its series as the other one is into that, counted from the same end of
/// the body where the slices say so.
fn same_share(from: &Content, to: &Content) -> usize {
    let last = |c: &Content| c.viewport.frame_count().saturating_sub(1);
    if last(from) == 0 {
        return 0;
    }
    let way = |c: &Content| {
        let slices = c.geometry();
        let origin = |i| slices.slice(i).map(|s| s.plane.origin);
        let (first, end) = (origin(0)?, origin(last(c))?);
        Some(std::array::from_fn::<f64, 3, _>(|i| end[i] - first[i]))
    };
    let turned = way(from)
        .zip(way(to))
        .is_some_and(|(a, b)| viewer_types::dot(a, b) < 0.0);
    let share = from.viewport.state().frame as f64 / last(from) as f64;
    let share = if turned { 1.0 - share } else { share };
    (share * last(to) as f64).round() as usize
}

/// The match of the images that both show now.
fn matched(from: &Content, to: &Content) -> Result<HandMatch, Refusal> {
    let (a, b) = (from.geometry(), to.geometry());
    let image = |c: &Content| c.viewport.state().frame;
    let slices = (a.slice(image(from)), b.slice(image(to)));
    let views = (from.viewport.free_view(), to.viewport.free_view());
    match (slices, views) {
        ((Some(a), Some(b)), (Some(from), Some(to))) => {
            HandMatch::of_images((a, from.center), (b, to.center))
        }
        _ => Err(Refusal::NoGeometry),
    }
}

/// None when one of them has no date.
fn age(mine: &StudyRow, other: &StudyRow) -> Option<&'static str> {
    if mine.study_date.is_empty() || other.study_date.is_empty() {
        return None;
    }
    let times = !mine.study_time.is_empty() && !other.study_time.is_empty();
    let when = |s: &StudyRow| {
        let time = if times { s.study_time.as_str() } else { "" };
        (s.study_date.clone(), time.to_owned())
    };
    Some(match when(mine).cmp(&when(other)) {
        std::cmp::Ordering::Less => "EARLIER",
        std::cmp::Ordering::Greater => "LATER",
        std::cmp::Ordering::Equal => "SAME TIME",
    })
}

fn earlier_entry(row: &StudyRow, this: Option<&StudyRow>) -> String {
    let mut text = format!("{}  {}", date(&row.study_date), row.modalities.join(" "));
    if !row.description.is_empty() {
        text += "  ";
        text += &row.description;
    }
    if this.is_some_and(|t| PatientDifference::between(t, row).any()) {
        text += "  (name or birth date differs)";
    }
    text
}
