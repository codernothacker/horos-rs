//! What the program shows now, as far as a step can be about it. A step compares how it was at
//! its beginning with how it is now, so it does not matter which way the user took.

use super::chapters::At;
use crate::volume3d::Mode;
use eframe::egui::ViewportId;
use viewer_roi::Shape;
use viewer_roi_tools::Tool;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub image: usize,
    /// Where `shapes` are: the images of all tiles that count, of both studies.
    pub on: Vec<usize>,
    /// Centre and width.
    pub window: [f64; 2],
    /// It is one of those that are offered by name.
    pub ready_window: bool,
    pub zoom: f64,
    pub center: [f64; 2],
    pub is_reset: bool,
    pub tiles: usize,
    pub alone: bool,
    /// ROIs there.
    pub shapes: Vec<Shape>,
    pub tool: Option<Tool>,
    pub keys: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Planes {
    pub cross: [f64; 3],
    pub normals: [[f64; 3]; 3],
    /// The thickest one, in mm.
    pub slab: f64,
}

impl Planes {
    /// Along the axes of the patient, as the practice studies are.
    pub fn is_straight(&self) -> bool {
        let along = |n: &[f64; 3]| n.iter().any(|v| v.abs() > 0.9999);
        self.normals.iter().all(along)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Volume {
    pub direction: [f64; 3],
    pub mode: Mode,
    pub preset: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub front: At,
    /// The window that has it.
    pub window: Option<ViewportId>,
    /// A mouse button is down, so something may be half done.
    pub works: bool,
    /// It shows its images, or the list its studies.
    pub ready: bool,
    /// Reports of imports that have come, and whether one is open.
    pub reports: u32,
    pub report: bool,
    /// What is typed into the search of the list.
    pub search: String,
    pub table: bool,
    pub view: Option<View>,
    /// The image of the other study of a pair.
    pub other: Option<usize>,
    pub planes: Option<Planes>,
    pub volume: Option<Volume>,
    /// A page for images as files, and one for paper, is in front.
    pub exports: bool,
    pub prints: bool,
    pub menu_bar: bool,
    /// The command search is open.
    pub searches: bool,
    pub keys_of_horos: bool,
}

impl Facts {
    pub fn is_at(&self, at: At) -> bool {
        match at {
            At::Anywhere => true,
            At::List => matches!(self.front, At::List | At::Patients),
            At::Viewer => matches!(self.front, At::Viewer | At::Pair),
            at => self.front == at,
        }
    }

    pub fn tool(&self) -> Option<Tool> {
        self.view.as_ref()?.tool
    }

    fn count(&self, is_it: fn(&Shape) -> bool) -> usize {
        let shapes = self.view.iter().flat_map(|v| &v.shapes);
        shapes.filter(|s| is_it(s)).count()
    }

    pub fn lengths(&self) -> usize {
        self.count(|s| matches!(s, Shape::Length { .. }))
    }

    pub fn ovals(&self) -> usize {
        self.count(|s| matches!(s, Shape::Oval { .. }))
    }
}
