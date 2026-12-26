//! Hanging protocols: which layout and series order a study opens with.

use serde::{Deserialize, Serialize};
use viewer_types::{Vec3, dot};

use crate::layout::Grid;
use crate::viewport::WindowPreset;

/// What a protocol is chosen by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StudySummary {
    pub modalities: Vec<String>,
    pub description: Option<String>,
}

/// What a series is placed by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeriesSummary {
    pub modality: Option<String>,
    pub description: Option<String>,
    pub number: Option<i32>,
    pub frames: usize,
    /// See [`PlaneKind::of`].
    pub plane: Option<PlaneKind>,
    /// `L` or `R`, and how it was taken, such as `CC`. Needed for mammograms only.
    pub laterality: Option<char>,
    pub projection: Option<String>,
}

impl SeriesSummary {
    /// Place of a mammogram as they hang everywhere: R CC and L CC above R MLO and L MLO, so
    /// that the breasts lie back to back. The usual views come before others from above or
    /// from the side.
    fn place_of_mammogram(&self) -> Option<(u8, bool)> {
        if self.modality.as_deref() != Some("MG") {
            return None;
        }
        let view = self.projection.as_deref()?.trim().to_uppercase();
        let left = u8::from(match self.laterality? {
            'R' => false,
            'L' => true,
            _ => return None,
        });
        match view.as_str() {
            "MLO" | "ML" | "LM" | "LMO" => Some((2 + left, view != "MLO")),
            _ if view.contains("CC") => Some((left, view != "CC")),
            _ => None,
        }
    }
}

/// The order in which series are placed that no rule names: by number, and mammograms by view
/// and side, one of each before the second ones.
fn in_order(series: &[SeriesSummary]) -> Vec<usize> {
    let by_number = |i: &usize| (series[*i].number.is_none(), series[*i].number, *i);
    let mut all: Vec<usize> = (0..series.len()).collect();
    all.sort_by_key(by_number);
    let places: Vec<_> = series
        .iter()
        .map(SeriesSummary::place_of_mammogram)
        .collect();
    let mut first = Vec::new();
    for place in 0..4 {
        let here = all
            .iter()
            .filter(|i| places[**i].is_some_and(|p| p.0 == place));
        first.extend(
            here.min_by_key(|i| (places[**i].map(|p| p.1), by_number(i)))
                .copied(),
        );
    }
    all.retain(|i| !first.contains(i));
    first.extend(all);
    first
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaneKind {
    Axial,
    Coronal,
    Sagittal,
}

impl PlaneKind {
    /// The nearest standard plane; `None` when the normal is over 30 degrees from all axes.
    pub fn of(normal: Vec3) -> Option<Self> {
        let length = dot(normal, normal).sqrt();
        let near = |i: usize| normal[i].abs() / length >= 0.75f64.sqrt();
        [Self::Sagittal, Self::Coronal, Self::Axial]
            .into_iter()
            .enumerate()
            .find_map(|(i, kind)| near(i).then_some(kind))
    }
}

/// How many viewports to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutRule {
    Grid(Grid),
    /// One viewport per series, up to a limit.
    AllSeries {
        max: u32,
    },
}

/// Selects the series for one viewport. Conditions that are absent always hold.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeriesRule {
    pub modality: Option<String>,
    /// All of these texts occur in the series description; upper and lower case are equal.
    pub description: Vec<String>,
    /// None of these texts occur in the series description.
    pub not_description: Vec<String>,
    pub plane: Option<PlaneKind>,
    pub min_frames: usize,
    /// Images per viewport.
    pub tiling: Grid,
    /// Window to open with instead of the default.
    pub window: Option<WindowPreset>,
}

impl SeriesRule {
    fn matches(&self, series: &SeriesSummary) -> bool {
        let text = series.description.as_deref().unwrap_or("");
        self.modality
            .as_ref()
            .is_none_or(|m| Some(m) == series.modality.as_ref())
            && self.description.iter().all(|word| contains(text, word))
            && !self.not_description.iter().any(|word| contains(text, word))
            && (self.plane.is_none() || self.plane == series.plane)
            && series.frames >= self.min_frames
    }
}

/// The window that images open with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpeningWindow {
    /// The one in the file, or else the usual range.
    #[default]
    OfTheFile,
    /// Smallest to largest value.
    FullDynamic,
    /// In the unit on screen, which is SUV for PET.
    Values { center: f64, width: f64 },
}

/// Which earlier study opens beside. The same patient is always asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Previous {
    pub same_modality: bool,
    pub same_description: bool,
}

impl Previous {
    /// Position of the first of `earlier` that fits. Upper and lower case are equal in
    /// descriptions, and a study without one is equal to none.
    pub fn choose(&self, now: &StudySummary, earlier: &[StudySummary]) -> Option<usize> {
        let text = |s: &StudySummary| {
            let text = s.description.as_deref().unwrap_or("").trim();
            (!text.is_empty()).then(|| text.to_lowercase())
        };
        earlier.iter().position(|e| {
            let modality = now.modalities.iter().any(|m| e.modalities.contains(m));
            (!self.same_modality || modality)
                && (!self.same_description || (text(now).is_some() && text(now) == text(e)))
        })
    }
}

/// Rows and columns, and images in a viewport, as far as they can still be looked at.
pub const MOST_ROWS: u32 = 8;
/// See [`LayoutRule::AllSeries`].
pub const MOST_SERIES: u32 = 16;

/// Plain data, for storing as JSON or in another form.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HangingProtocol {
    pub name: String,
    /// All of these are in the study. Empty matches every study.
    #[serde(default)]
    pub modalities: Vec<String>,
    /// One of these occurs in the study description; upper and lower case are equal. Empty
    /// matches every description.
    #[serde(default)]
    pub descriptions: Vec<String>,
    pub layout: LayoutRule,
    /// One rule per viewport, in reading order. A series is used once.
    #[serde(default)]
    pub series: Vec<SeriesRule>,
    /// Tiling of viewports that no rule covers.
    #[serde(default)]
    pub tiling: Grid,
    /// Keep a viewport empty when its rule matches no series, instead of closing the gap.
    #[serde(default)]
    pub keep_empty: bool,
    /// Series are shown again when there are fewer of them than viewports.
    #[serde(default)]
    pub repeat: bool,
    /// For the series of the first modality, or for all when none is named. A rule for a
    /// viewport goes before.
    #[serde(default)]
    pub window: OpeningWindow,
    /// Whether series scroll together, and whether changes go to all of them. `None` leaves
    /// it as it is.
    #[serde(default)]
    pub sync: Option<bool>,
    #[serde(default)]
    pub propagate: Option<bool>,
    #[serde(default)]
    pub previous: Option<Previous>,
}

impl HangingProtocol {
    /// Shows one series.
    pub fn named(name: &str) -> Self {
        Self {
            name: name.into(),
            modalities: Vec::new(),
            descriptions: Vec::new(),
            layout: LayoutRule::Grid(Grid::default()),
            series: Vec::new(),
            tiling: Grid::default(),
            keep_empty: false,
            repeat: false,
            window: OpeningWindow::OfTheFile,
            sync: None,
            propagate: None,
            previous: None,
        }
    }

    /// With all sizes brought to what can be shown, for data that anybody may have written.
    pub fn checked(mut self) -> Self {
        let small = |g: Grid| Grid::new(g.rows().min(MOST_ROWS), g.columns().min(MOST_ROWS));
        self.layout = match self.layout {
            LayoutRule::Grid(grid) => LayoutRule::Grid(small(grid)),
            LayoutRule::AllSeries { max } => LayoutRule::AllSeries {
                max: max.clamp(1, MOST_SERIES),
            },
        };
        self.tiling = small(self.tiling);
        self.series.truncate((MOST_ROWS * MOST_ROWS) as usize);
        let is_window = |center: f64, width: f64| {
            center.is_finite() && width.is_finite() && width > 0.0 && width < 1e9
        };
        for rule in &mut self.series {
            rule.tiling = small(rule.tiling);
            rule.window.take_if(|w| !is_window(w.center, w.width));
        }
        if let OpeningWindow::Values { center, width } = self.window
            && !is_window(center, width)
        {
            self.window = OpeningWindow::OfTheFile;
        }
        self
    }

    /// Whether [`HangingProtocol::window`] is meant for a series of this modality.
    pub fn window_is_for(&self, modality: Option<&str>) -> bool {
        self.modalities
            .first()
            .is_none_or(|m| Some(m.as_str()) == modality)
    }

    /// Layouts to open with unless the user has others. They leave the order of the series
    /// alone; only a PET/CT study begins with its CT, and mammograms hang by view and side.
    pub fn defaults() -> Vec<Self> {
        let protocol = |name: &str, modalities: &[&str], layout: LayoutRule| Self {
            modalities: modalities.iter().map(|m| (*m).to_owned()).collect(),
            layout,
            ..Self::named(name)
        };
        let of = |modality: &str| SeriesRule {
            modality: Some(modality.into()),
            min_frames: 2,
            ..SeriesRule::default()
        };
        let all = |max| LayoutRule::AllSeries { max };
        vec![
            Self {
                series: vec![of("CT"), of("PT")],
                ..protocol("PET/CT", &["PT", "CT"], LayoutRule::Grid(Grid::new(1, 2)))
            },
            protocol("Mammography", &["MG"], all(4)),
            protocol("MR", &["MR"], all(4)),
            protocol("Radiographs", &["DX"], all(2)),
            protocol("Radiographs", &["CR"], all(2)),
            protocol("One series", &[], LayoutRule::Grid(Grid::default())),
        ]
    }

    /// Length of the matching description text and number of modalities, for ranking.
    fn score(&self, study: &StudySummary) -> Option<(bool, usize, usize)> {
        if !self.modalities.iter().all(|m| study.modalities.contains(m)) {
            return None;
        }
        let text = study.description.as_deref().unwrap_or("");
        let found = self
            .descriptions
            .iter()
            .filter(|d| contains(text, d))
            .map(String::len)
            .max();
        if !self.descriptions.is_empty() && found.is_none() {
            return None;
        }
        Some((found.is_some(), self.modalities.len(), found.unwrap_or(0)))
    }
}

/// The best match: a protocol with a matching description before one without, then the one
/// that names more modalities, then the longer description text, then the first in the list.
pub fn select_protocol<'a>(
    protocols: &'a [HangingProtocol],
    study: &StudySummary,
) -> Option<&'a HangingProtocol> {
    protocols
        .iter()
        .filter_map(|p| Some((p.score(study)?, p)))
        .reduce(|best, next| if next.0 > best.0 { next } else { best })
        .map(|(_, p)| p)
}

/// Those that fit a study, in the order of the list.
pub fn fitting_protocols<'a>(
    protocols: &'a [HangingProtocol],
    study: &'a StudySummary,
) -> impl Iterator<Item = &'a HangingProtocol> {
    protocols.iter().filter(|p| p.score(study).is_some())
}

/// Content of one viewport.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    /// Index into the series given to [`hang`].
    pub series: Option<usize>,
    pub tiling: Grid,
    pub window: Option<WindowPreset>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hanging {
    pub grid: Grid,
    /// One per cell, in reading order.
    pub viewports: Vec<Placement>,
    /// Series that found no place, in series order.
    pub unplaced: Vec<usize>,
}

/// Places series in viewports. Rules come first; the rest fill the remaining cells by series
/// number, and mammograms by view and side. `aspect` is the width / height of the area, for [`LayoutRule::AllSeries`].
pub fn hang(protocol: &HangingProtocol, series: &[SeriesSummary], aspect: f64) -> Hanging {
    let order = in_order(series);
    let mut waiting = order.clone();
    let mut viewports = Vec::new();
    for rule in &protocol.series {
        let found = waiting.iter().position(|i| rule.matches(&series[*i]));
        if found.is_some() || protocol.keep_empty {
            viewports.push(Placement {
                series: found.map(|at| waiting.remove(at)),
                tiling: rule.tiling,
                window: rule.window.clone(),
            });
        }
    }
    let grid = match protocol.layout {
        LayoutRule::Grid(grid) => grid,
        LayoutRule::AllSeries { max } => {
            let count = (viewports.len() + waiting.len()).min(max as usize);
            Grid::for_count(count, aspect)
        }
    };
    // Rules beyond the last cell give their series back.
    for extra in viewports.drain(grid.cells().min(viewports.len())..) {
        waiting.extend(extra.series);
    }
    waiting.sort_by_key(|i| order.iter().position(|o| o == i));
    let shown = viewports.iter().filter_map(|v| v.series);
    let mut again: Vec<usize> = shown.chain(waiting.iter().copied()).collect();
    again.truncate(if protocol.repeat { grid.cells() } else { 0 });
    let mut again = again.iter().cycle();
    while viewports.len() < grid.cells() {
        let next = (!waiting.is_empty()).then(|| waiting.remove(0));
        let next = next.or_else(|| again.next().copied());
        viewports.push(Placement {
            series: next,
            tiling: protocol.tiling,
            window: None,
        });
    }
    Hanging {
        grid,
        viewports,
        unplaced: waiting,
    }
}

fn contains(text: &str, part: &str) -> bool {
    text.to_lowercase().contains(&part.to_lowercase())
}
