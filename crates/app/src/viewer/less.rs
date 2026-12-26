//! One series less another one of the same place, for example with and without contrast medium,
//! or multiplied by it, or with it as one of the colours.
//! The other one is that of the fusion: it is loaded, checked and moved by hand as there.

use super::fusion::Wanted;
use super::tile::Content;
use crate::mpr::look::unit_of;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_engine::{
    CancelToken, DisplayUnit, FrameHeader, Joined, JoinedHow, Limits, LoadError, LoadedFrame,
    PixelUnit, Primary, Steps, Windowing, less_series, series_as_colour, subtraction_window,
    times_series,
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
    pub mode: Mode,
    /// Of a subtraction. All differences without them.
    pub limits: Option<Limits>,
}

/// What is done with the values of the other series.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Less,
    Times,
    /// With the windows of the image and of the other series, as they were when it was chosen.
    /// They are not there before both are on the screen.
    Colour(Primary, Option<[Steps; 2]>),
}

impl Mode {
    pub const ALL: [Self; 5] = [
        Self::Less,
        Self::Times,
        Self::Colour(Primary::Red, None),
        Self::Colour(Primary::Green, None),
        Self::Colour(Primary::Blue, None),
    ];

    /// The same whatever the windows are.
    pub fn is_like(self, other: Self) -> bool {
        match (self, other) {
            (Self::Colour(a, _), Self::Colour(b, _)) => a == b,
            _ => self == other,
        }
    }

    /// For menus and buttons.
    pub fn name(self) -> &'static str {
        match self {
            Self::Less => "Subtract",
            Self::Times => "Multiply",
            Self::Colour(Primary::Red, _) => "In red",
            Self::Colour(Primary::Green, _) => "In green",
            Self::Colour(Primary::Blue, _) => "In blue",
        }
    }

    /// Of the tool while it is on.
    pub fn title(self) -> &'static str {
        match self {
            Self::Less => "Subtraction",
            Self::Times => "Multiplied",
            Self::Colour(..) => self.name(),
        }
    }

    /// What the image is then, in a word.
    pub fn done(self) -> &'static str {
        match self {
            Self::Less => "subtracted",
            Self::Times => "multiplied",
            Self::Colour(..) => "colours joined",
        }
    }

    /// Of the image that is to be.
    pub fn result(self) -> &'static str {
        match self {
            Self::Less => "subtraction",
            Self::Times => "multiplication",
            Self::Colour(..) => "image in colours",
        }
    }

    /// As a part of the name of a series.
    pub fn with(self, name: &str) -> String {
        match self {
            Self::Less => format!("less {name}"),
            Self::Times => format!("times {name}"),
            Self::Colour(colour, _) => format!("{name} in {}", colour.name()),
        }
    }

    fn joined(self, limited: bool) -> JoinedHow {
        match self {
            Self::Less if limited => JoinedHow::LessWithinLimits,
            Self::Less => JoinedHow::Less,
            Self::Times => JoinedHow::Times,
            Self::Colour(..) => JoinedHow::Colour,
        }
    }
}

/// How the values of a window are drawn, as light from none to all.
fn steps(windowing: Windowing, inverted: bool) -> Steps {
    Steps {
        window: windowing.to_exact().window,
        inverted,
    }
}

/// In the files of the program.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedLess {
    on: bool,
    /// Those of the image, of the other series and of the difference.
    limits: Option<[[f32; 2]; 3]>,
    bone: Option<f32>,
    /// The name of a [`Mode`], nothing for a subtraction.
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    /// Centre, width and whether it is inverted, of the image and of the other series.
    #[serde(skip_serializing_if = "Option::is_none")]
    windows: Option<[(f64, f64, bool); 2]>,
}

impl SavedLess {
    pub fn new(how: Option<How>) -> Self {
        let limits = how.and_then(|h| h.limits);
        Self {
            on: how.is_some(),
            limits: limits.map(|l| [l.image, l.other, l.difference]),
            bone: limits.and_then(|l| l.bone),
            mode: how
                .filter(|h| h.mode != Mode::Less)
                .map(|h| h.mode.name().into()),
            windows: match how.map(|h| h.mode) {
                Some(Mode::Colour(_, windows)) => {
                    windows.map(|w| w.map(|s| (s.window.center, s.window.width, s.inverted)))
                }
                _ => None,
            },
        }
    }

    fn mode(&self) -> Mode {
        let name = self.mode.as_deref();
        let mode = Mode::ALL.into_iter().find(|m| Some(m.name()) == name);
        let good = |(center, width, _): &(f64, f64, bool)| {
            center.is_finite() && width.is_finite() && *width > 0.0
        };
        let windows = self.windows.filter(|w| w.iter().all(good));
        match mode.unwrap_or_default() {
            Mode::Colour(colour, _) => Mode::Colour(
                colour,
                windows.map(|w| {
                    w.map(|(center, width, inverted)| Steps {
                        window: Window { center, width },
                        inverted,
                    })
                }),
            ),
            mode => mode,
        }
    }

    pub fn how(&self) -> Option<How> {
        let good = |v: &f32| v.is_finite();
        let limits = self.limits.filter(|l| l.as_flattened().iter().all(good));
        self.on.then(|| How {
            mode: self.mode(),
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
                 the result as a series and make the slab there.",
            ));
        }
        if let Some(why) = &self.trouble {
            return Err(LoadError::decode(format!("{why}.")));
        }
        let volume = &self.wanted.volume;
        let mode = self.how.mode;
        let alike = volume.unit() == &header.unit && volume.inverted() == image.frame.inverted;
        if mode == Mode::Less && !alike {
            return Err(LoadError::decode(
                "The two series have values of different kinds.",
            ));
        }
        let size = [image.frame.width, image.frame.height];
        let (other, refusal) = self
            .wanted
            .values(header, size, self.how.mode == Mode::Less)
            .map_err(LoadError::decode)?;
        cancel.check()?;
        let limits = self.how.limits.as_ref().filter(|_| mode == Mode::Less);
        let gray = |values: Vec<f32>, window| Frame {
            pixels: Pixels::Gray(values.into()),
            default_window: window,
            voi_function: VoiFunction::LinearExact,
            voi_lut: None,
            ..image.frame.clone()
        };
        let mut words = match mode {
            Mode::Less => format!("Subtraction: less {}", self.name),
            Mode::Times => format!("Multiplied by {}", self.name),
            Mode::Colour(colour, _) => format!("{} in {}", self.name, colour.name()),
        };
        if let Some([x, y, z]) = self.wanted.moved_by() {
            words += &format!(", moved by hand X {x:+.2}, Y {y:+.2}, Z {z:+.2} mm");
        }
        let frame = match mode {
            Mode::Less => {
                let values = less_series(values, &other, limits, cancel)?;
                let window = match limits {
                    None => subtraction_window(&values),
                    Some(limits) => {
                        let [least, most] = limits.difference.map(f64::from);
                        Some(Window {
                            center: (least + most) / 2.0,
                            width: (most - least).max(1.0),
                        })
                    }
                };
                gray(values, window)
            }
            // All products are seen at first.
            Mode::Times => gray(times_series(values, &other, cancel)?, None),
            Mode::Colour(colour, windows) => {
                let [ours, theirs] =
                    windows.ok_or_else(|| LoadError::decode("The windows are not known yet."))?;
                // A number stays beside its name when the line is too long.
                let unit =
                    |s: Steps, unit: &DisplayUnit| unit.window(s.window).replace(": ", ":\u{a0}");
                words += &format!(
                    ", {}\nThe image in the other colours, {}",
                    unit(theirs, &unit_of(volume)),
                    unit(
                        ours,
                        &DisplayUnit::new(header.suv_factor, header.unit.label())
                    ),
                );
                let colours = series_as_colour((values, ours), (&other, theirs), colour, cancel)?;
                Frame {
                    pixels: Pixels::Rgba8(colours.into()),
                    inverted: false,
                    default_window: None,
                    voi_function: VoiFunction::Linear,
                    voi_lut: None,
                    ..image.frame.clone()
                }
            }
        };
        let by_hand = volume.warnings().iter();
        let by_hand = by_hand
            .into_iter()
            .any(|w| matches!(w, Warning::ChangedValues { .. }));
        if let Some(limits) = limits {
            words += &format!("\nOnly between limits: {}", limits.text());
        }
        if let Some(refusal) = refusal {
            words += &match mode {
                Mode::Less => format!("\nSubtracted by user choice: {refusal}"),
                _ => format!("\nJoined by user choice: {refusal}"),
            };
        }
        let own = mode == Mode::Less;
        let header = FrameHeader {
            joined: Some(Joined {
                how: mode.joined(limits.is_some()),
                words: words.into(),
            }),
            // Those of the file are for the whole image.
            presets: Vec::new(),
            changed: header.changed || by_hand,
            color: header.color || matches!(mode, Mode::Colour(..)),
            // A product is in neither of the units.
            unit: match own {
                true => header.unit.clone(),
                false => PixelUnit::Unspecified,
            },
            suv_factor: header.suv_factor.filter(|_| own),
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
        if matches!(how.mode, Mode::Colour(_, None)) {
            return None;
        }
        Some(Less {
            wanted: over.wanted()?,
            name: over.name(),
            series: over.row.id,
            how,
            trouble: self.less_trouble().filter(|_| how.mode == Mode::Less),
        })
    }

    /// Takes over the windows on the screen for a series in one of the colours. They are those of
    /// the values of the files, so it waits until these are shown.
    pub(super) fn take_windows(&mut self) {
        let Some(Mode::Colour(colour, None)) = self.changes.less.map(|h| h.mode) else {
            return;
        };
        let over = self.over.as_ref();
        let Some((look, volume)) = over.and_then(|o| Some((o.look.as_ref()?, o.volume()?))) else {
            return;
        };
        let Some((_, shown)) = self.shown().filter(|(_, f)| f.header.joined.is_none()) else {
            return;
        };
        let Some(mut windowing) = self.viewport.windowing() else {
            return;
        };
        if windowing.function == VoiFunction::Lut {
            // A table has no window. All values of the image are then between dark and light.
            let Some([least, most]) = self.viewport.image().and_then(|i| i.range) else {
                return;
            };
            windowing = Windowing {
                window: Window {
                    center: (least + most) / 2.0,
                    width: (most - least).max(1e-6),
                },
                function: VoiFunction::LinearExact,
            };
        }
        let theirs = Windowing {
            window: look.window,
            function: look.voi,
        };
        let windows = [
            // "Invert" turns all of the image around, also with the other series in it.
            steps(windowing, shown.frame.inverted),
            steps(theirs, look.invert != volume.inverted()),
        ];
        self.changes.less = Some(How {
            mode: Mode::Colour(colour, Some(windows)),
            limits: None,
        });
    }

    /// Both are there, and the next step is [`Self::take_windows`].
    pub(super) fn awaits_windows(&self) -> bool {
        let wanted = matches!(
            self.changes.less,
            Some(How {
                mode: Mode::Colour(_, None),
                ..
            })
        );
        let over = self.over.as_ref();
        wanted && over.is_some_and(|o| o.volume().is_some()) && self.shown().is_some()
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
