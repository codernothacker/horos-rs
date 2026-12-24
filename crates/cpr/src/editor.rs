//! The points of a path while a user sets them, with undo.

use viewer_mpr::Grid;
use viewer_types::Vec3;

use crate::path::{Path, PathError, check_points};

/// Older steps are forgotten. With [`crate::MAX_POINTS`] points each they take 2.4 MB.
const MAX_UNDO: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    /// After the last point.
    Add(Vec3),
    /// Before the point with this index. See [`Path::insert_index`].
    Insert(usize, Vec3),
    Move(usize, Vec3),
    Delete(usize),
    Clear,
}

/// Points in patient space, and the steps to undo.
#[derive(Clone, Default)]
pub struct PathEditor {
    points: Vec<Vec3>,
    undo: Vec<Vec<Vec3>>,
    redo: Vec<Vec<Vec3>>,
    /// The points when the drag began.
    drag: Option<Vec<Vec3>>,
}

impl PathEditor {
    /// To go on with points from elsewhere, such as an automatic centreline.
    pub fn from_points(points: Vec<Vec3>) -> Result<Self, PathError> {
        check_points(&points)?;
        Ok(Self {
            points,
            ..Self::default()
        })
    }

    pub fn points(&self) -> &[Vec3] {
        &self.points
    }

    /// Refuses, and changes nothing, when a point is not finite or too far away, when two
    /// neighbours would be at the same place, or there would be too many. A change that alters
    /// nothing is no step to undo.
    pub fn apply(&mut self, edit: Edit) -> Result<(), PathError> {
        let mut points = self.points.clone();
        let count = points.len();
        match edit {
            Edit::Add(p) => points.push(p),
            Edit::Insert(i, p) if i <= count => points.insert(i, p),
            Edit::Move(i, p) if i < count => points[i] = p,
            Edit::Delete(i) if i < count => {
                points.remove(i);
            }
            Edit::Insert(i, _) | Edit::Move(i, _) | Edit::Delete(i) => {
                return Err(PathError::NoSuchPoint(i));
            }
            Edit::Clear => points.clear(),
        }
        check_points(&points)?;
        if points != self.points {
            let before = std::mem::replace(&mut self.points, points);
            if self.drag.is_none() {
                self.remember(before);
            }
        }
        Ok(())
    }

    fn remember(&mut self, before: Vec<Vec3>) {
        if self.undo.len() == MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
    }

    /// All edits until [`Self::end_drag`] are one step to undo.
    pub fn begin_drag(&mut self) {
        self.end_drag();
        self.drag = Some(self.points.clone());
    }

    pub fn end_drag(&mut self) {
        if let Some(before) = self.drag.take()
            && before != self.points
        {
            self.remember(before);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.drag.as_ref().is_some_and(|d| *d != self.points)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Also ends a drag.
    pub fn undo(&mut self) -> bool {
        self.end_drag();
        let Some(before) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.points, before));
        true
    }

    pub fn redo(&mut self) -> bool {
        self.end_drag();
        let Some(after) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.points, after));
        true
    }

    /// The curve through the points. See [`Path::new`].
    pub fn path(&self, reference: Option<Vec3>) -> Result<Path, PathError> {
        Path::new(&self.points, reference)
    }

    /// Points that are not in the volume. They are allowed; the image has no values there.
    pub fn outside(&self, grid: &Grid) -> Vec<usize> {
        (0..self.points.len())
            .filter(|i| !inside(grid, self.points[*i]))
            .collect()
    }
}

/// Within half a voxel of the outermost centres, as for the reslicer.
pub(crate) fn inside(grid: &Grid, p: Vec3) -> bool {
    let (v, dims) = (grid.to_voxel(p), grid.dims());
    (0..3).all(|i| v[i] >= -0.5 && v[i] <= f64::from(dims[i]) - 0.5)
}
