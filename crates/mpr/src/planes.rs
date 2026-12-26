//! Three linked planes through one crosshair.

use std::collections::VecDeque;

use viewer_types::{PlaneGeometry, Vec3, cross, dot};

use crate::grid::Grid;
use crate::math::{add, along, finite, length, rotate, scale, sub, unit};
use crate::view::{
    DrawPlane, Quality, Slab, SlabMode, ViewOutput, draw_plane, labels, plane_line, slab_samples,
};

/// Steps that can be undone; the oldest are dropped.
const HISTORY: usize = 20_000;
const MAX_VIEW: u32 = 16_384;
const ZOOM: [f64; 2] = [0.05, 200.0];

/// Named after the direction the view starts from. With [`Start::Acquisition`] that is the
/// nearest one, and after a rotation it is only a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum View {
    /// Seen from the feet: patient's right on the left, front on top. Its normal points to
    /// the head.
    Axial,
    /// Seen from the front: patient's right on the left, head on top. Its normal points to
    /// the back.
    Coronal,
    /// Seen from the patient's left: front on the left, head on top. Its normal points to the
    /// patient's right.
    Sagittal,
}

impl View {
    pub const ALL: [Self; 3] = [Self::Axial, Self::Coronal, Self::Sagittal];

    pub fn others(self) -> [Self; 2] {
        match self {
            Self::Axial => [Self::Coronal, Self::Sagittal],
            Self::Coronal => [Self::Axial, Self::Sagittal],
            Self::Sagittal => [Self::Axial, Self::Coronal],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Start {
    /// The axes of the patient.
    #[default]
    Patient,
    /// The planes of the acquisition. One view is parallel to the slices. Each keeps the
    /// orientation on screen of the nearest patient plane, so the slices may appear turned by
    /// a multiple of 90 degrees against the original images.
    Acquisition,
}

/// Values that are not finite, and [`Command::RotateLines`] of a plane in its own view, are
/// ignored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// The crosshair stops at the outermost voxel centres on its way to a point.
    MoveCrosshair { to: Vec3 },
    /// To a pixel of a view, in the plane of the view.
    MoveInView { view: View, pixel: [f64; 2] },
    /// Along the normal of a view, in voxel sizes of that direction. Stops at the edge.
    Scroll { view: View, steps: f64 },
    /// Turns the lines of the other two planes clockwise in this view, that is, those planes
    /// about its normal through the crosshair. The view itself does not change. With `only`,
    /// the other plane stays, and the three are no longer perpendicular ("oblique only").
    RotateLines {
        view: View,
        radians: f64,
        only: Option<View>,
    },
    /// Turns the image of a view clockwise about the middle of the view. The planes stay.
    Turn { view: View, radians: f64 },
    /// `None` for all views. A thickness of 0 gives a thin plane.
    SetSlab {
        view: Option<View>,
        thickness: f64,
        mode: SlabMode,
    },
    /// Keeps what is at `anchor`, in pixels, where it is.
    Zoom {
        view: View,
        factor: f64,
        anchor: [f64; 2],
    },
    /// The image follows the mouse. In pixels.
    Pan { view: View, by: [f64; 2] },
    /// Back to the start. Can be undone.
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pane {
    row: Vec3,
    col: Vec3,
    /// Its projection on the plane is in the middle of the view.
    focus: Vec3,
    /// Width and height that zoom 1 shows, mm.
    field: [f64; 2],
    zoom: f64,
    thickness: f64,
    mode: SlabMode,
}

impl Pane {
    fn normal(&self) -> Vec3 {
        cross(self.row, self.col)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct State {
    center: Vec3,
    panes: [Pane; 3],
    linked: bool,
}

/// How the planes were at a moment, to know it again. Without the sizes of the views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment(State);

/// The state of an MPR window. It belongs to a [`Grid`], not to a volume, so all phases of a
/// time series share it.
#[derive(Clone, Debug)]
pub struct MprPlanes {
    grid: Grid,
    start: State,
    state: State,
    sizes: [[u32; 2]; 3],
    /// How much of the height of each view something covers at its bottom, from 0 to 1.
    covered: [f64; 3],
    undo: VecDeque<State>,
    redo: Vec<State>,
    /// The state before a drag that is still going on.
    gesture: Option<State>,
}

/// The rotation by multiples of 90 degrees that brings the acquisition axes nearest to those
/// of the patient, applied to them. Right-handed, first the axis nearest to left, then to
/// back, then to head.
fn nearest_patient_axes(axes: [Vec3; 3]) -> [Vec3; 3] {
    const ORDERS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [1, 2, 0],
        [2, 0, 1],
        [0, 2, 1],
        [2, 1, 0],
        [1, 0, 2],
    ];
    let mut best = (f64::NEG_INFINITY, axes);
    for order in ORDERS {
        for signs in 0..4u32 {
            let sign = |i: u32| if signs >> i & 1 == 1 { -1.0 } else { 1.0 };
            let x = scale(axes[order[0]], sign(0));
            let y = scale(axes[order[1]], sign(1));
            let candidate = [x, y, cross(x, y)];
            let match_ = candidate[0][0] + candidate[1][1] + candidate[2][2];
            // On a tie the first one wins, also after rounding.
            if match_ > best.0 + 1e-9 {
                best = (match_, candidate);
            }
        }
    }
    best.1
}

impl State {
    fn new(grid: &Grid, start: Start) -> Self {
        let [left, back, head] = match start {
            Start::Patient => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            Start::Acquisition => nearest_patient_axes(grid.axes()),
        };
        let (center, corners) = (grid.center(), grid.corners());
        let feet = scale(head, -1.0);
        let panes = [(left, back), (left, feet), (back, feet)].map(|(row, col)| {
            let extent = |d: Vec3| {
                let at = corners.map(|c| dot(c, d));
                let max = at.into_iter().fold(f64::NEG_INFINITY, f64::max);
                max - at.into_iter().fold(f64::INFINITY, f64::min)
            };
            Pane {
                row,
                col,
                focus: center,
                field: [extent(row), extent(col)],
                zoom: 1.0,
                thickness: 0.0,
                mode: SlabMode::Mean,
            }
        });
        let mut state = Self {
            center,
            panes,
            linked: true,
        };
        state.straighten();
        state
    }

    /// Removes rounding errors, so that they do not add up.
    fn straighten(&mut self) {
        let mut normals = self.panes.map(|p| unit(p.normal()));
        if self.linked {
            let [a, c, _] = normals;
            let c = unit(along(c, a, -dot(a, c)));
            // Head x back = right, the normals of the three views.
            normals = [a, c, cross(a, c)];
        }
        for (pane, normal) in self.panes.iter_mut().zip(normals) {
            pane.row = unit(along(pane.row, normal, -dot(pane.row, normal)));
            pane.col = cross(normal, pane.row);
        }
    }
}

impl MprPlanes {
    /// `sizes` of the views in pixels, in the order of [`View::ALL`].
    pub fn new(grid: Grid, start: Start, sizes: [[u32; 2]; 3]) -> Self {
        let state = State::new(&grid, start);
        let mut planes = Self {
            grid,
            start: state,
            state,
            sizes,
            covered: [0.0; 3],
            undo: VecDeque::new(),
            redo: Vec::new(),
            gesture: None,
        };
        for view in View::ALL {
            planes.resize(view, sizes[view as usize]);
        }
        planes
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// Not a step that can be undone. The visible area is kept.
    pub fn resize(&mut self, view: View, size: [u32; 2]) {
        self.sizes[view as usize] = size.map(|n| n.clamp(1, MAX_VIEW));
    }

    /// Something covers this part of the height of a view at its bottom, from 0 to 1. The
    /// whole volume then fits above it. Not a step that can be undone.
    pub fn leave_free(&mut self, view: View, covered: f64) {
        if covered.is_finite() {
            self.covered[view as usize] = covered.clamp(0.0, 0.5);
        }
    }

    /// Width and height of what is not covered, in pixels.
    fn free(&self, view: View) -> [f64; 2] {
        let [w, h] = self.sizes[view as usize].map(f64::from);
        [w, h * (1.0 - self.covered[view as usize])]
    }

    /// The pixel in the middle of what is not covered. There is what a view is moved to.
    pub fn middle(&self, view: View) -> [f64; 2] {
        self.free(view).map(|n| (n - 1.0) / 2.0)
    }

    pub fn moment(&self) -> Moment {
        Moment(self.state)
    }

    pub fn crosshair(&self) -> Vec3 {
        self.state.center
    }

    /// Unit normal of a view.
    pub fn normal(&self, view: View) -> Vec3 {
        self.state.panes[view as usize].normal()
    }

    /// The planes are perpendicular to each other: none was rotated alone since the start or
    /// the last reset.
    pub fn is_linked(&self) -> bool {
        self.state.linked
    }

    pub fn zoom(&self, view: View) -> f64 {
        self.state.panes[view as usize].zoom
    }

    /// Thickness and mode of the slab.
    pub fn slab(&self, view: View) -> (f64, SlabMode) {
        let pane = &self.state.panes[view as usize];
        (pane.thickness, pane.mode)
    }

    /// The plane of a view, pixel by pixel.
    pub fn plane(&self, view: View) -> PlaneGeometry {
        let (pane, size) = (&self.state.panes[view as usize], self.free(view));
        let spacing = (pane.field[0] / size[0]).max(pane.field[1] / size[1]) / pane.zoom;
        let normal = pane.normal();
        let off = dot(sub(self.state.center, pane.focus), normal);
        let middle = along(pane.focus, normal, off);
        let half = self.middle(view).map(|n| n * spacing);
        PlaneGeometry {
            origin: along(along(middle, pane.row, -half[0]), pane.col, -half[1]),
            row_dir: pane.row,
            col_dir: pane.col,
            col_spacing: spacing,
            row_spacing: spacing,
        }
    }

    /// `false` when nothing changed. Each change is one step to undo, except during a drag.
    pub fn apply(&mut self, command: Command) -> bool {
        let Some(next) = self.next(command) else {
            return false;
        };
        let valid = next.panes.iter().all(|p| {
            finite(p.row)
                && finite(p.col)
                && finite(p.focus)
                && (length(p.row) - 1.0).abs() < 1e-9
                && (length(p.col) - 1.0).abs() < 1e-9
        });
        if next == self.state || !valid || !finite(next.center) {
            return false;
        }
        if self.gesture.is_none() {
            self.remember(self.state);
        }
        self.redo.clear();
        self.state = next;
        true
    }

    fn remember(&mut self, state: State) {
        if self.undo.len() == HISTORY {
            self.undo.pop_front();
        }
        self.undo.push_back(state);
    }

    fn next(&self, command: Command) -> Option<State> {
        let mut next = self.state;
        match command {
            Command::MoveCrosshair { to } => {
                next.center = self.moved(to)?;
            }
            Command::MoveInView { view, pixel } => {
                let to = self.plane(view).pixel_to_patient(pixel[0], pixel[1]);
                next.center = self.moved(to)?;
            }
            Command::Scroll { view, steps } => {
                let normal = self.normal(view);
                let step = self.grid.voxel_size_along(normal);
                next.center = self.moved(along(next.center, normal, step * steps))?;
            }
            Command::RotateLines {
                view,
                radians,
                only,
            } => {
                if !radians.is_finite() || only == Some(view) || radians == 0.0 {
                    return None;
                }
                let (axis, center) = (self.normal(view), next.center);
                for other in view.others() {
                    if only.is_some_and(|o| o != other) {
                        continue;
                    }
                    let pane = &mut next.panes[other as usize];
                    pane.row = rotate(pane.row, axis, radians);
                    pane.col = rotate(pane.col, axis, radians);
                    let arm = sub(pane.focus, center);
                    pane.focus = add(center, rotate(arm, axis, radians));
                }
                next.linked &= only.is_none();
                next.straighten();
            }
            Command::Turn { view, radians } => {
                if !radians.is_finite() || radians == 0.0 {
                    return None;
                }
                let pane = &mut next.panes[view as usize];
                // The image goes the other way than the directions of the view.
                pane.row = rotate(pane.row, pane.normal(), -radians);
                pane.col = rotate(pane.col, pane.normal(), -radians);
                next.straighten();
            }
            Command::SetSlab {
                view,
                thickness,
                mode,
            } => {
                if !thickness.is_finite() {
                    return None;
                }
                let thickness = thickness.clamp(0.0, self.grid.diagonal());
                for v in View::ALL {
                    if view.is_none_or(|only| only == v) {
                        let pane = &mut next.panes[v as usize];
                        (pane.thickness, pane.mode) = (thickness, mode);
                    }
                }
            }
            Command::Zoom {
                view,
                factor,
                anchor,
            } => {
                if !(factor.is_finite() && factor > 0.0 && anchor.iter().all(|v| v.is_finite())) {
                    return None;
                }
                let pane = &mut next.panes[view as usize];
                let zoom = (pane.zoom * factor).clamp(ZOOM[0], ZOOM[1]);
                // The anchor keeps its patient point: its distance from the middle shrinks.
                let plane = self.plane(view);
                let middle = self.middle(view);
                let keep = 1.0 - pane.zoom / zoom;
                let mm: [f64; 2] =
                    std::array::from_fn(|i| (anchor[i] - middle[i]) * plane.col_spacing * keep);
                pane.focus = self.shifted(pane, mm);
                pane.zoom = zoom;
            }
            Command::Pan { view, by } => {
                if !by.iter().all(|v| v.is_finite()) {
                    return None;
                }
                let mm = by.map(|v| v * self.plane(view).col_spacing);
                let pane = &mut next.panes[view as usize];
                pane.focus = self.shifted(pane, mm.map(|v| -v));
            }
            Command::Reset => next = self.start,
        }
        Some(next)
    }

    /// The middle of a view after a shift along its rows and columns, mm. It stays in the
    /// volume, on the straight way from the crosshair, so that the image cannot get lost.
    fn shifted(&self, pane: &Pane, by: [f64; 2]) -> Vec3 {
        let (center, normal) = (self.state.center, pane.normal());
        let middle = along(pane.focus, normal, dot(sub(center, pane.focus), normal));
        let to = along(along(middle, pane.row, by[0]), pane.col, by[1]);
        self.grid.clip_move(center, to)
    }

    fn moved(&self, to: Vec3) -> Option<Vec3> {
        finite(to).then(|| self.grid.clip_move(self.state.center, to))
    }

    /// Until [`Self::end_drag`], all changes together are one step to undo.
    pub fn begin_drag(&mut self) {
        self.gesture.get_or_insert(self.state);
    }

    pub fn end_drag(&mut self) {
        if let Some(before) = self.gesture.take()
            && before != self.state
        {
            self.remember(before);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.gesture.is_some_and(|g| g != self.state)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Restores the exact state before the last step. Ends a drag. `false` when there is none.
    pub fn undo(&mut self) -> bool {
        self.end_drag();
        let Some(previous) = self.undo.pop_back() else {
            return false;
        };
        self.redo.push(self.state);
        self.state = previous;
        true
    }

    pub fn redo(&mut self) -> bool {
        self.end_drag();
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.remember(self.state);
        self.state = next;
        true
    }

    pub fn output(&self, view: View, quality: Quality) -> ViewOutput {
        let plane = self.plane(view);
        let size = self.sizes[view as usize];
        let (thickness, mode) = self.slab(view);
        let slab = Slab {
            mode,
            thickness,
            samples: slab_samples(&self.grid, self.normal(view), thickness),
        };
        let draw: DrawPlane = draw_plane(&plane, size, slab, quality);
        let (c, r, _) = plane.patient_to_pixel(self.state.center);
        let lines = view.others().map(|other| {
            let (thickness, _) = self.slab(other);
            let normal = self.normal(other);
            plane_line(&plane, size, other, self.state.center, normal, thickness)
        });
        ViewOutput {
            view,
            plane,
            size,
            draw,
            crosshair: [c, r],
            lines,
            labels: labels(&plane),
        }
    }
}
