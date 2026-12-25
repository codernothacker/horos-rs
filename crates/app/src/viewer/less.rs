//! One series less another one of the same place, for example with and without contrast medium.
//! The other one is that of the fusion: it is loaded, checked and moved by hand as there.

use super::fusion::Wanted;
use super::tile::Content;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_engine::{
    CancelToken, FrameHeader, Joined, JoinedHow, Limits, LoadError, LoadedFrame, less_series,
    subtraction_window,
};
use viewer_library::SeriesId;
use viewer_mpr::Warning;
use viewer_types::{Frame, Pixels, VoiFunction, Window};

/// Pixels and slices of the two series differ by no more than this part of their size.
const SAME: f64 = 0.02;

/// Why there is no difference where one of the series ends before the other one.
pub const BEYOND: &str = "The other series does not reach this image.";

/// What the user wants, also while the other series is still being read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct How {
    /// All differences without them.
    pub limits: Option<Limits>,
}

/// In the files of the program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedLess {
    on: bool,
    /// Those of the image, of the other series and of the difference.
    limits: Option<[[f32; 2]; 3]>,
    bone: Option<f32>,
}

impl SavedLess {
    pub fn new(how: Option<How>) -> Self {
        let limits = how.and_then(|h| h.limits);
        Self {
            on: how.is_some(),
            limits: limits.map(|l| [l.image, l.other, l.difference]),
            bone: limits.and_then(|l| l.bone),
        }
    }

    pub fn how(&self) -> Option<How> {
        let good = |v: &f32| v.is_finite();
        let limits = self.limits.filter(|l| l.as_flattened().iter().all(good));
        self.on.then(|| How {
            limits: limits.map(|[image, other, difference]| Limits {
                image,
                other,
                difference,
                bone: self.bone.filter(good),
            }),
        })
    }
}

/// The other series with its values, and how it is taken off.
#[derive(Clone, Debug, PartialEq)]
pub struct Less {
    pub wanted: Wanted,
    pub name: String,
    pub how: How,
    pub series: SeriesId,
    /// Why the slices do not fit.
    pub trouble: Option<String>,
}

impl Less {
    /// `image` is at its place already.
    pub fn of(&self, image: &LoadedFrame, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        let Pixels::Gray(values) = &image.frame.pixels else {
            return Err(LoadError::decode("The image has colours."));
        };
        let header = &image.header;
        if header.slab.as_ref().is_some_and(|s| s.images > 1) {
            return Err(LoadError::decode(
                "A thick slab has no other thickness to be compared with. Switch it off, or save \
                 the difference as a series and make the slab there.",
            ));
        }
        if let Some(why) = &self.trouble {
            return Err(LoadError::decode(format!("{why}.")));
        }
        let volume = &self.wanted.volume;
        if volume.unit() != &header.unit || volume.inverted() != image.frame.inverted {
            return Err(LoadError::decode(
                "The two series have values of different kinds.",
            ));
        }
        let size = [image.frame.width, image.frame.height];
        let (other, refusal) = self
            .wanted
            .values(header, size)
            .map_err(LoadError::decode)?;
        cancel.check()?;
        let values = less_series(values, &other, self.how.limits.as_ref(), cancel)?;
        let window = match &self.how.limits {
            None => subtraction_window(&values),
            Some(limits) => {
                let [least, most] = limits.difference.map(f64::from);
                Some(Window {
                    center: (least + most) / 2.0,
                    width: (most - least).max(1.0),
                })
            }
        };
        let by_hand = volume.warnings().iter();
        let by_hand = by_hand
            .into_iter()
            .any(|w| matches!(w, Warning::ChangedValues { .. }));
        let mut words = format!("Subtraction: less {}", self.name);
        if let Some([x, y, z]) = self.wanted.moved_by() {
            words += &format!(", moved by hand X {x:+.2}, Y {y:+.2}, Z {z:+.2} mm");
        }
        if let Some(limits) = &self.how.limits {
            words += &format!("\nOnly between limits: {}", limits.text());
        }
        if let Some(refusal) = refusal {
            words += &format!("\nSubtracted by user choice: {refusal}");
        }
        let frame = Frame {
            pixels: Pixels::Gray(values.into()),
            default_window: window,
            voi_function: VoiFunction::LinearExact,
            voi_lut: None,
            ..image.frame.clone()
        };
        let header = FrameHeader {
            joined: Some(Joined {
                how: match self.how.limits {
                    None => JoinedHow::Less,
                    Some(_) => JoinedHow::LessWithinLimits,
                },
                words: words.into(),
            }),
            // Those of the file are for the whole image.
            presets: Vec::new(),
            changed: header.changed || by_hand,
            ..FrameHeader::clone(header)
        };
        let mut made = LoadedFrame::new(frame, Arc::new(header));
        made.overlays.clone_from(&image.overlays);
        made.overlay_error.clone_from(&image.overlay_error);
        Ok(made)
    }
}

/// Why two rows of pixels or slices do not fit. `what` differs, in mm.
pub(super) fn differ(what: &str, ours: f64, theirs: f64) -> Option<String> {
    let same = (ours - theirs).abs() <= SAME * ours.abs().max(theirs.abs());
    (!same).then(|| format!("{what} differ: {ours:.2} and {theirs:.2} mm"))
}

impl Content {
    /// The series on top is taken off instead of being laid over the images.
    pub fn set_less(&mut self, how: Option<How>) {
        self.changes.less = how.filter(|_| self.over.is_some());
        if self.changes.less.is_some() {
            // One of them at a time.
            self.end_subtraction();
            self.set_flat(false);
        }
    }

    pub fn less(&self) -> Option<How> {
        self.changes.less
    }

    /// With the values of the other series. `None` until they are there.
    pub(super) fn less_ready(&self) -> Option<Less> {
        let (how, over) = (self.changes.less?, self.over.as_ref()?);
        Some(Less {
            wanted: over.wanted()?,
            name: over.name(),
            series: over.row.id,
            how,
            trouble: self.less_trouble(),
        })
    }

    /// Slices that are closer or further apart are of another thickness, or miss something
    /// between them.
    fn less_trouble(&self) -> Option<String> {
        let over = self.over.as_ref()?;
        let index = self.viewport.state().frame;
        let ours = self.series.geometry().spacing_at(index)?;
        let grid = over.volume()?.grid();
        let normal = self.file_header()?.geometry?.normal();
        differ(
            "The distances between slices",
            ours,
            grid.voxel_size_along(normal),
        )
    }
}
