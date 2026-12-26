//! The planes of a window, with what is needed to make them again after a new start.
//!
//! [`MprPlanes`] keeps its state to itself. The turns are noted here, because where the
//! planes point to depends on all of them in their order. Places, slabs and zoom follow from
//! the present state.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use viewer_mpr::{Command, Grid, MprPlanes, Quality, SlabMode, Start, View, ViewOutput};
use viewer_types::{PlaneGeometry, Vec3};

/// More turns than anybody makes. The oldest states are forgotten then.
const REMEMBERED: usize = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Turn {
    view: usize,
    radians: f64,
    only: Option<usize>,
}

/// The directions of all three planes, bit by bit: undo restores exactly these.
type Directions = [[u64; 6]; 3];

pub struct Planes {
    planes: MprPlanes,
    turns: HashMap<Directions, Vec<Turn>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPlanes {
    turns: Vec<Turn>,
    crosshair: Vec3,
    /// Thickness and mode, zoom, and the patient point in the middle.
    views: Vec<(f64, u8, f64, Vec3)>,
}

const MODES: [SlabMode; 3] = [SlabMode::Mean, SlabMode::Max, SlabMode::Min];

impl Planes {
    pub fn new(grid: Grid, start: Start) -> Self {
        Self {
            planes: MprPlanes::new(grid, start, [[256; 2]; 3]),
            turns: HashMap::new(),
        }
    }

    fn directions(&self) -> Directions {
        View::ALL.map(|v| {
            let PlaneGeometry {
                row_dir, col_dir, ..
            } = self.planes.plane(v);
            let mut bits = [0; 6];
            for (b, v) in bits.iter_mut().zip(row_dir.into_iter().chain(col_dir)) {
                *b = v.to_bits();
            }
            bits
        })
    }

    fn turns(&self) -> Vec<Turn> {
        let known = self.turns.get(&self.directions());
        known.cloned().unwrap_or_default()
    }

    pub fn apply(&mut self, command: Command) -> bool {
        let (view, radians, only) = match command {
            Command::RotateLines {
                view,
                radians,
                only,
            } => (view, radians, only),
            // A line of a plane in its own view stands for a turn of the image.
            Command::Turn { view, radians } => (view, radians, Some(view)),
            _ => return self.planes.apply(command),
        };
        let mut turns = self.turns();
        if !self.planes.apply(command) {
            return false;
        }
        let turn = Turn {
            view: view as usize,
            radians,
            only: only.map(|v| v as usize),
        };
        match turns.last_mut() {
            // During a drag there are many small ones.
            Some(last) if (last.view, last.only) == (turn.view, turn.only) => {
                last.radians += radians;
            }
            _ => turns.push(turn),
        }
        if self.turns.len() >= REMEMBERED {
            self.turns.clear();
        }
        self.turns.insert(self.directions(), turns);
        true
    }

    pub fn undo(&mut self) -> bool {
        self.planes.undo()
    }

    pub fn redo(&mut self) -> bool {
        self.planes.redo()
    }

    pub fn begin_drag(&mut self) {
        self.planes.begin_drag();
    }

    pub fn end_drag(&mut self) {
        self.planes.end_drag();
    }

    pub fn resize(&mut self, view: View, size: [u32; 2]) {
        self.planes.resize(view, size);
    }

    pub fn leave_free(&mut self, view: View, covered: f64) {
        self.planes.leave_free(view, covered);
    }

    pub fn output(&self, view: View) -> ViewOutput {
        self.planes.output(view, Quality::Full)
    }

    pub fn get(&self) -> &MprPlanes {
        &self.planes
    }

    /// The whole volume in the middle of a view.
    pub fn fit(&mut self, view: View) {
        let anchor = self.planes.middle(view);
        let factor = 1.0 / self.planes.zoom(view);
        self.begin_drag();
        self.apply(Command::Zoom {
            view,
            factor,
            anchor,
        });
        self.bring_to_middle(view, self.planes.grid().center());
        self.end_drag();
    }

    /// Gives the other views the magnification of this one. Their crosshair stays where it is.
    /// Not a step of its own for undo.
    pub fn same_zoom(&mut self, view: View) {
        let mm = self.output(view).plane.col_spacing;
        for other in View::ALL.into_iter().filter(|v| *v != view) {
            let out = self.output(other);
            let (factor, anchor) = (out.plane.col_spacing / mm, out.crosshair);
            if (factor - 1.0).abs() > 1e-9 {
                self.apply(Command::Zoom {
                    view: other,
                    factor,
                    anchor,
                });
            }
        }
    }

    fn bring_to_middle(&mut self, view: View, point: Vec3) {
        let out = self.output(view);
        let (c, r, _) = out.plane.patient_to_pixel(point);
        let [middle_c, middle_r] = self.planes.middle(view);
        let by = [middle_c - c, middle_r - r];
        self.apply(Command::Pan { view, by });
    }

    pub fn save(&self) -> SavedPlanes {
        let views = View::ALL.map(|v| {
            let (thickness, mode) = self.planes.slab(v);
            let mode = MODES.iter().position(|m| *m == mode).unwrap_or(0) as u8;
            let out = self.output(v);
            let [c, r] = self.planes.middle(v);
            let middle = out.plane.pixel_to_patient(c, r);
            (thickness, mode, self.planes.zoom(v), middle)
        });
        SavedPlanes {
            turns: self.turns(),
            crosshair: self.planes.crosshair(),
            views: views.into(),
        }
    }

    pub fn restore(&mut self, saved: &SavedPlanes) {
        self.begin_drag();
        for t in &saved.turns {
            let only = t.only.and_then(|v| View::ALL.get(v));
            let (radians, only) = (t.radians, only.copied());
            if let Some(view) = View::ALL.get(t.view).copied() {
                self.apply(match only == Some(view) {
                    true => Command::Turn { view, radians },
                    false => Command::RotateLines {
                        view,
                        radians,
                        only,
                    },
                });
            }
        }
        self.apply(Command::MoveCrosshair {
            to: saved.crosshair,
        });
        for (view, (thickness, mode, zoom, middle)) in View::ALL.into_iter().zip(&saved.views) {
            self.apply(Command::SetSlab {
                view: Some(view),
                thickness: *thickness,
                mode: *MODES.get(usize::from(*mode)).unwrap_or(&SlabMode::Mean),
            });
            self.apply(Command::Zoom {
                view,
                factor: zoom / self.planes.zoom(view),
                anchor: [0.0; 2],
            });
            self.bring_to_middle(view, *middle);
        }
        self.end_drag();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planes() -> Planes {
        let first = PlaneGeometry {
            origin: [-60.0, -40.0, 10.0],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        };
        let grid = Grid::new([120, 90, 40], first, [0.0, 0.0, 2.0]).unwrap();
        let mut p = Planes::new(grid, Start::Patient);
        for (view, size) in View::ALL
            .into_iter()
            .zip([[300, 200], [150, 111], [97, 200]])
        {
            p.resize(view, size);
        }
        p
    }

    fn turn(view: View, radians: f64, only: Option<View>) -> Command {
        Command::RotateLines {
            view,
            radians,
            only,
        }
    }

    #[test]
    fn planes_are_the_same_after_a_restart() {
        let mut p = planes();
        p.apply(turn(View::Axial, 0.3, None));
        p.begin_drag();
        for _ in 0..40 {
            p.apply(turn(View::Coronal, 0.01, None));
        }
        p.end_drag();
        // Taken back, so it must leave no trace.
        p.apply(turn(View::Sagittal, 1.0, None));
        p.undo();
        p.apply(Command::MoveCrosshair {
            to: [5.0, -12.0, 40.0],
        });
        p.apply(turn(View::Sagittal, -0.2, Some(View::Axial)));
        p.apply(Command::SetSlab {
            view: Some(View::Coronal),
            thickness: 12.5,
            mode: SlabMode::Max,
        });
        p.apply(Command::Zoom {
            view: View::Axial,
            factor: 2.5,
            anchor: [20.0, 170.0],
        });
        p.apply(Command::Pan {
            view: View::Sagittal,
            by: [6.0, -9.0],
        });

        let text = serde_json::to_string(&p.save()).unwrap();
        let mut again = planes();
        again.restore(&serde_json::from_str(&text).unwrap());
        for view in View::ALL {
            let (a, b) = (p.output(view), again.output(view));
            for corner in [[0.0, 0.0], [90.0, 0.0], [0.0, 90.0]] {
                let at = |o: &ViewOutput| o.plane.pixel_to_patient(corner[0], corner[1]);
                let far = std::array::from_fn::<f64, 3, _>(|i| at(&a)[i] - at(&b)[i]);
                assert!(far.iter().all(|d| d.abs() < 1e-6), "{view:?} {far:?}");
            }
            assert_eq!(a.draw.slab, b.draw.slab);
        }
        assert_eq!(p.get().is_linked(), again.get().is_linked());
        // One step to undo, back to the start.
        again.undo();
        assert!(!again.get().can_undo());
    }

    #[test]
    fn fit_shows_the_whole_volume_again() {
        let mut p = planes();
        let before = p.output(View::Axial).plane;
        p.apply(Command::Zoom {
            view: View::Axial,
            factor: 4.0,
            anchor: [3.0, 3.0],
        });
        p.apply(Command::Pan {
            view: View::Axial,
            by: [50.0, 20.0],
        });
        p.fit(View::Axial);
        let after = p.output(View::Axial).plane;
        for i in 0..3 {
            assert!((before.origin[i] - after.origin[i]).abs() < 1e-9);
        }
        p.undo();
        assert_eq!(p.get().zoom(View::Axial), 4.0);
    }
}
