//! Studies open as a hanging protocol says, and the user can choose another one.

use super::arranged::is_own;
use super::{Answer, Content, StudyView, Tile, ViewContext, is_shown_first};
use crate::arrange;
use crate::feature::{FeatureTab, Kind, Request};
use crate::look::search;
use crate::tasks::{Bus, Message, Services};
use eframe::egui::Ui;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use viewer_engine::{
    Command, DisplayUnit, FrameSource, Grid, HangingProtocol, OpeningWindow, Previous,
    SeriesGeometry, SeriesSummary, Slice, StudySummary, WindowChoice, fitting_protocols, hang,
    select_protocol,
};
use viewer_library::{PatientDifference, SeriesId, SeriesRow, StudyId, StudyRow};
use viewer_types::{Vec3, Window};

/// More are not read from a file.
const MOST: usize = 500;
/// Studies with more series of them are not of the usual kind, and would open late.
const MOST_MAMMOGRAMS: usize = 40;

/// Those of the user, in their order. The list may be empty.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Protocols(pub Vec<HangingProtocol>);

impl Default for Protocols {
    fn default() -> Self {
        Self(HangingProtocol::defaults())
    }
}

impl<'de> Deserialize<'de> for Protocols {
    /// One that cannot be read does not take the others along.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Value::Array(all) = Value::deserialize(d)? else {
            return Ok(Self::default());
        };
        let read = |v: &Value| HangingProtocol::deserialize(v).ok();
        let good: Vec<_> = all.iter().take(MOST).filter_map(read).collect();
        // Nothing but damage is not a wish to have none.
        if good.is_empty() && !all.is_empty() {
            return Ok(Self::default());
        }
        Ok(Self(
            good.into_iter().map(HangingProtocol::checked).collect(),
        ))
    }
}

/// Side and projection of the first image, for series of mammograms.
pub(super) type Sides = HashMap<SeriesId, (Option<char>, Option<String>)>;

/// Reads one header for each of the mammograms, as the library does not have the sides. Not on
/// the thread of the windows.
pub(super) fn sides_of(series: &[SeriesRow]) -> Sides {
    let source = viewer_engine::DicomSource::default();
    let mammograms = series.iter().filter(|s| s.modality == "MG");
    let first = mammograms.filter_map(|s| Some((s.id, s.representative.as_ref()?)));
    let read = first.take(MOST_MAMMOGRAMS).filter_map(|(id, image)| {
        let file = source.header(&image.source).ok()?.file;
        Some((id, (file.laterality, file.projection.clone())))
    });
    read.collect()
}

/// What a protocol wants for a view, until it is done.
#[derive(Default)]
pub(super) struct Hung {
    protocols: Arc<Vec<HangingProtocol>>,
    /// The one that is used.
    pub name: Option<String>,
    /// Series on their way into tiles, and how they begin.
    begin: Vec<(SeriesId, Grid, OpeningWindow)>,
    /// For the settings: whether series scroll together, and whether changes go to all.
    switches: Option<[Option<bool>; 2]>,
    /// Tiles without a series are meant to be so.
    pub keeps_empty: bool,
    /// Nobody asks for an earlier study beside this one.
    alone: bool,
    came_along: bool,
    pub sides: Sides,
    /// A CT and the PET that is laid over it as soon as both are there.
    pub to_fuse: Option<[SeriesId; 2]>,
    /// The question for an earlier study whose answer counts.
    looking: Option<u64>,
}

impl Hung {
    /// The view shows what was saved, and nothing of a protocol. Empty tiles were so then.
    pub fn shown_as_saved(&mut self) {
        *self = Self {
            protocols: Arc::clone(&self.protocols),
            sides: std::mem::take(&mut self.sides),
            keeps_empty: true,
            alone: true,
            ..Self::default()
        };
    }
}

/// As protocols see a study.
pub fn study_summary(row: &StudyRow) -> StudySummary {
    StudySummary {
        modalities: row.modalities.clone(),
        description: Some(row.description.clone()),
    }
}

impl StudyView {
    /// Call right after [`Self::open`].
    pub fn hang_by(&mut self, protocols: &Protocols) {
        self.hung.protocols = Arc::new(protocols.0.clone());
    }

    /// The study is there because of another one, so none is opened because of it.
    pub fn without_previous(&mut self) {
        self.hung.alone = true;
        self.hung.looking = None;
    }

    /// It was opened by the protocol of the study beside it.
    pub fn come_with_another(&mut self) {
        self.without_previous();
        self.hung.came_along = true;
    }

    pub fn came_along(&self) -> bool {
        self.hung.came_along
    }

    /// The name of the protocol that the study hangs by.
    pub fn protocol(&self) -> Option<&str> {
        self.hung.name.as_deref()
    }

    /// By the protocol that fits best.
    pub(super) fn hang(&mut self, services: Services) {
        let Some(study) = self.row.as_ref().map(study_summary) else {
            return;
        };
        let protocols = Arc::clone(&self.hung.protocols);
        if let Some(protocol) = select_protocol(&protocols, &study) {
            self.apply_protocol(protocol, services);
        }
    }

    pub fn apply_protocol(&mut self, protocol: &HangingProtocol, services: Services) {
        let summary = |s: &SeriesRow| SeriesSummary {
            number: s.series_number,
            description: Some(s.description.clone()),
            modality: Some(s.modality.clone()),
            plane: None,
            laterality: self.hung.sides.get(&s.id).and_then(|s| s.0),
            projection: self.hung.sides.get(&s.id).and_then(|s| s.1.clone()),
            frames: s.frame_count as usize,
        };
        let with_images = self.series.iter().filter(|s| is_shown_first(s));
        let (ids, series): (Vec<_>, Vec<_>) = with_images.map(|s| (s.id, summary(s))).unzip();
        if ids.is_empty() {
            return;
        }
        // About the shape of the area beside the list of series on usual displays.
        let hanging = hang(protocol, &series, 1.6);
        self.laid_out = true;
        self.enlarged = None;
        self.grid = hanging.grid;
        self.tiles.clear();
        self.tiles.resize_with(self.grid.cells(), Tile::default);
        self.active = 0;
        self.before.clear();
        self.hung.begin.clear();
        for (i, place) in hanging.viewports.iter().enumerate() {
            let Some((id, about)) = place.series.map(|s| (ids[s], &series[s])) else {
                continue;
            };
            let window = match &place.window {
                Some(p) => OpeningWindow::Values {
                    center: p.center,
                    width: p.width,
                },
                None if protocol.window_is_for(about.modality.as_deref()) => protocol.window,
                None => OpeningWindow::OfTheFile,
            };
            self.hung.begin.push((id, place.tiling, window));
            self.show_series(i, id, services);
        }
        let hung = |modality: &str| {
            let mut all = hanging.viewports.iter().filter_map(|v| v.series);
            all.find(|s| series[*s].modality.as_deref() == Some(modality))
        };
        let pet_ct = ["PT", "CT"].map(String::from);
        let pet_ct = pet_ct.iter().all(|m| protocol.modalities.contains(m));
        let pair = hung("CT").zip(hung("PT")).filter(|_| pet_ct);
        self.hung.to_fuse = pair.map(|(ct, pet)| [ids[ct], ids[pet]]);
        let first = self.tiles.iter().position(|t| t.series().is_some());
        self.active = first.unwrap_or(0);
        self.hung.name = Some(protocol.name.clone());
        self.hung.keeps_empty = protocol.keep_empty;
        self.hung.switches = Some([protocol.sync, protocol.propagate]);
        self.hung.looking = None;
        if let Some(previous) = protocol.previous.filter(|_| !self.hung.alone) {
            self.look_for_previous(previous, services);
        }
    }

    fn look_for_previous(&mut self, previous: Previous, services: Services) {
        self.requests += 1;
        self.hung.looking = Some(self.requests);
        let library = services.library.clone();
        let (view, request, study) = (self.id, self.requests, self.study);
        services.tasks.query(move |bus: &Bus| {
            let find = || -> Result<_, viewer_library::Error> {
                let Some(now) = library.study(study)? else {
                    return Ok(None);
                };
                let all = library.studies_of_patient(study)?;
                Ok(choose_previous(previous, &now, &all))
            };
            // Without an answer the study is simply alone.
            let found = find().ok().flatten();
            bus.send(Message::View(view, Answer::Previous(request, found)));
        });
    }

    pub(super) fn previous_found(
        &mut self,
        request: u64,
        found: Option<StudyId>,
        services: Services,
    ) {
        if self.hung.looking != Some(request) {
            return;
        }
        self.hung.looking = None;
        if let Some(study) = found {
            services.ask(Request::OpenPrevious(self.id, study));
        }
    }

    /// A series that was put into a tile by a protocol has its images now.
    pub(super) fn begin_as_hung(&mut self, series: SeriesId, tile: usize) {
        let at = self.hung.begin.iter().position(|b| b.0 == series);
        let Some((_, tiling, window)) = at.map(|i| self.hung.begin.remove(i)) else {
            return;
        };
        if let Some(content) = self.tiles.get_mut(tile).and_then(Tile::content_mut) {
            content.set_grid(tiling);
            content.window_soon = Some(window);
        }
    }

    /// Once in each frame.
    pub(super) fn follow_protocol(&mut self, cx: &mut ViewContext) {
        if let Some([sync, propagate]) = self.hung.switches.take() {
            let s = &mut *cx.settings;
            s.sync_position = sync.unwrap_or(s.sync_position);
            if let Some(on) = propagate {
                (s.sync_window, s.sync_zoom) = (on, on);
            }
        }
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.begin_with_window();
            content.begin_inside();
        }
    }

    /// Those that fit the study, with a dot at the one that is used, and the way to change them.
    pub(super) fn protocol_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let Some(study) = self.row.as_ref().map(study_summary) else {
            return;
        };
        let mut chosen = None;
        for protocol in fitting_protocols(&cx.settings.protocols.0, &study) {
            let on = self.hung.name.as_ref() == Some(&protocol.name);
            if ui.radio(on, &protocol.name).clicked() {
                chosen = Some(protocol.clone());
            }
        }
        if let Some(protocol) = chosen {
            self.apply_protocol(&protocol, cx.services);
            ui.close();
        }
        ui.separator();
        if ui.button("Hanging Protocols\u{2026}").clicked() {
            let tab = FeatureTab(Kind::Arrange, arrange::PROTOCOLS);
            cx.services.ask(Request::Show(tab));
            ui.close();
        }
    }

    pub(super) fn protocol_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        search::sub(ui, "Apply Window Protocol", |ui| {
            self.protocol_entries(ui, cx);
        });
    }
}

/// All images lie one behind the other in one direction, and none at the place of another.
fn is_volume(geometry: &SeriesGeometry) -> bool {
    let mut slices = geometry.slices.iter();
    let Some(first) = slices.next().and_then(Option::as_ref) else {
        return false;
    };
    let normal = first.normal();
    let along = |a: Vec3, b: Vec3| a.iter().zip(&b).map(|(a, b)| a * b).sum::<f64>();
    let height = |s: &Slice| along(s.plane.origin, normal);
    let mut before = height(first);
    let mut steps = slices.map(|slice| {
        let slice = slice.as_ref()?;
        let step = height(slice) - before;
        before += step;
        (along(slice.normal(), normal) > 0.999).then_some(step)
    });
    let Some(Some(way)) = steps.next() else {
        return false;
    };
    way.abs() > 1e-3 && steps.all(|s| s.is_some_and(|s| s * way.signum() > 1e-3))
}

/// The latest earlier study of certainly the same patient that is as wanted. `all` begins with
/// the latest.
fn choose_previous(previous: Previous, now: &StudyRow, all: &[StudyRow]) -> Option<StudyId> {
    let when = |s: &StudyRow| (s.study_date.clone(), s.study_time.clone());
    let earlier = all.iter().filter(|s| {
        s.id != now.id
            && !s.study_date.is_empty()
            && when(s) < when(now)
            && !PatientDifference::between(now, s).any()
    });
    let earlier: Vec<&StudyRow> = earlier.collect();
    let about: Vec<StudySummary> = earlier.iter().map(|s| study_summary(s)).collect();
    let at = previous.choose(&study_summary(now), &about)?;
    Some(earlier[at].id)
}

impl Content {
    /// The image is there, and its window is still that of the file.
    pub(super) fn gets_window(&self) -> bool {
        self.window_soon.is_some() && self.viewport.image().is_some()
    }

    /// Nothing says which image is to be seen first.
    pub(super) fn may_begin_inside(&self) -> bool {
        let several = self.viewport.frame_count() > 2;
        several && self.row.key_image_count == 0 && !is_own(self.row.id)
    }

    /// A volume often begins with images of nothing but air or zeros. Such a series is opened
    /// at its middle.
    fn begin_inside(&mut self) {
        if !self.middle_soon {
            return;
        }
        let Some(image) = self.viewport.image() else {
            return;
        };
        if image.range.is_none_or(|[least, most]| least != most) {
            self.middle_soon = false;
        } else if self.is_placed() {
            self.middle_soon = false;
            if self.phase_count().is_none() && is_volume(&self.series.geometry()) {
                self.go(self.viewport.frame_count() / 2, None);
            }
        }
    }

    /// Values in SUV need the header of the image.
    fn begin_with_window(&mut self) {
        let Some(window) = self.window_soon.filter(|_| self.gets_window()) else {
            return;
        };
        let command = match window {
            OpeningWindow::OfTheFile => None,
            OpeningWindow::FullDynamic => Some(Command::SetWindow(WindowChoice::AutoRange)),
            OpeningWindow::Values { center, width } => {
                let mut factor = 1.0;
                if self.row.modality == "PT" {
                    let frame = self.viewport.state().frame;
                    let Some(header) = self.series.header(frame) else {
                        return;
                    };
                    let known = header.ok().filter(|h| h.suv_factor.is_some());
                    // The numbers are meant for SUV and for nothing else.
                    let unit = known.and_then(|h| DisplayUnit::of_pet(&h));
                    match unit {
                        Some(unit) => factor = unit.factor,
                        None => {
                            self.window_soon = None;
                            return;
                        }
                    }
                }
                Some(Command::SetWindowValues(Window {
                    center: center / factor,
                    width: width / factor,
                }))
            }
        };
        self.window_soon = None;
        if let Some(command) = command {
            self.viewport.apply_unrecorded(command);
        }
    }
}
