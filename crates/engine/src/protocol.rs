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
#[serde(default, deny_unknown_fields)]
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

/// Plain data, for storing as JSON or in another form.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
}

impl HangingProtocol {
    /// Layouts to open with unless the user has others. They leave the order of the series
    /// alone; only a PET/CT study begins with its CT.
    pub fn defaults() -> Vec<Self> {
        let protocol = |name: &str, modalities: &[&str], layout: LayoutRule| Self {
            name: name.into(),
            modalities: modalities.iter().map(|m| (*m).to_owned()).collect(),
            descriptions: Vec::new(),
            layout,
            series: Vec::new(),
            tiling: Grid::default(),
            keep_empty: false,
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
/// number. `aspect` is the width / height of the area, for [`LayoutRule::AllSeries`].
pub fn hang(protocol: &HangingProtocol, series: &[SeriesSummary], aspect: f64) -> Hanging {
    let mut waiting: Vec<usize> = (0..series.len()).collect();
    waiting.sort_by_key(|i| (series[*i].number.is_none(), series[*i].number));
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
    waiting.sort_by_key(|i| (series[*i].number.is_none(), series[*i].number, *i));
    while viewports.len() < grid.cells() {
        let next = (!waiting.is_empty()).then(|| waiting.remove(0));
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
