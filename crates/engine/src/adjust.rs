//! What a person has set about images, between the files and all that shows or measures them:
//! a pixel size calibrated by hand, and pixel values that were replaced. The files stay as
//! they are.
//!
//! An image with a pixel size by hand has no position any more. The places of the other
//! images of its series and the size of its pixels would contradict each other, so nothing may
//! be cut, joined or measured through several of them; what needs positions refuses it. The
//! letters at its edges stay.

use crate::source::{CancelToken, FrameHeader, FrameSource, LoadError, LoadedFrame};
use std::sync::Arc;
use viewer_types::{FrameRef, Pixels};

/// How large a pixel is, by hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandSpacing {
    /// Between columns, between rows, in mm.
    pub spacing: [f64; 2],
    /// It is the size at the detector, not in the patient.
    pub at_detector: bool,
}

/// Pixels of an image of one size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    /// Row, first column, and the column after the last one. In order, without overlap.
    runs: Vec<[u32; 3]>,
}

impl Region {
    /// Of a picture of its pixels, row by row.
    pub fn of(width: u32, inside: &[bool]) -> Self {
        let mut runs = Vec::new();
        for (row, line) in (0..).zip(inside.chunks_exact((width as usize).max(1))) {
            let mut at = 0;
            for part in line.chunk_by(|a, b| a == b) {
                let next = at + part.len() as u32;
                if part[0] {
                    runs.push([row, at, next]);
                }
                at = next;
            }
        }
        Self { runs }
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    fn covers(&self, other: &Self) -> bool {
        other.runs.iter().all(|[row, from, to]| {
            let next = self.runs.partition_point(|r| (r[0], r[1]) <= (*row, *from));
            let run = next.checked_sub(1).map(|i| self.runs[i]);
            run.is_some_and(|r| r[0] == *row && r[2] >= *to)
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Everywhere,
    Inside(Arc<Region>),
    Outside(Arc<Region>),
}

impl Place {
    /// Whether it has every pixel of the other place, as far as that is simple to say.
    fn covers(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Everywhere, _) => true,
            (Self::Inside(a), Self::Inside(b)) => a.covers(b),
            (Self::Outside(a), Self::Outside(b)) => b.covers(a),
            _ => false,
        }
    }

    /// Calls `f` with the first and the end of every row of neighbours, as numbers of pixels.
    fn each(&self, width: usize, pixels: usize, mut f: impl FnMut(usize, usize)) {
        let region = match self {
            Self::Everywhere => return f(0, pixels),
            Self::Inside(region) | Self::Outside(region) => region,
        };
        let runs = region.runs.iter().map(|[row, from, to]| {
            let start = *row as usize * width;
            let at = |column: u32| (start + (column as usize).min(width)).min(pixels);
            (at(*from), at(*to))
        });
        if matches!(self, Self::Inside(_)) {
            return runs.for_each(|(from, to)| f(from, to));
        }
        let mut last = 0;
        for (from, to) in runs {
            f(last, from);
            last = to;
        }
        f(last, pixels);
    }
}

/// What becomes of the pixels of a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Work {
    /// Those from the first to the second limit get the value. With colour, red, green and
    /// blue each for itself.
    Set {
        value: f32,
        limits: [Option<f32>; 2],
    },
    /// What the file has.
    Restore,
}

/// "Set Pixel Values to..." or "Restore Content" of one image.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueChange {
    pub place: Place,
    pub work: Work,
}

/// `all` with one more change. What was brought back altogether is not kept, so a list without
/// changes stands for the image of the file.
pub fn with_change(all: &[ValueChange], change: ValueChange) -> Vec<ValueChange> {
    let mut all = all.to_vec();
    let restores = change.work == Work::Restore;
    if restores
        || matches!(
            change.work,
            Work::Set {
                limits: [None, None],
                ..
            }
        )
    {
        all.retain(|c| !change.place.covers(&c.place));
    }
    all.push(change);
    if all.iter().all(|c| c.work == Work::Restore) {
        all.clear();
    }
    all
}

/// The changed pixels.
fn changed(pixels: &Pixels, width: u32, changes: &[ValueChange]) -> Pixels {
    let width = width as usize;
    match pixels {
        Pixels::Gray(original) => {
            let mut now = original.to_vec();
            for change in changes {
                let count = now.len();
                change.place.each(width, count, |from, to| {
                    let now = &mut now[from..to];
                    match change.work {
                        Work::Restore => now.copy_from_slice(&original[from..to]),
                        Work::Set { value, limits } => {
                            let hit = now.iter_mut().filter(|v| within(**v, limits));
                            hit.for_each(|v| *v = value);
                        }
                    }
                });
            }
            Pixels::Gray(now.into())
        }
        Pixels::Rgba8(original) => {
            let mut now = original.to_vec();
            for change in changes {
                let count = now.len() / 4;
                change.place.each(width, count, |from, to| {
                    let now = &mut now[4 * from..4 * to];
                    match change.work {
                        Work::Restore => now.copy_from_slice(&original[4 * from..4 * to]),
                        Work::Set { value, limits } => {
                            let value = value.round().clamp(0.0, 255.0) as u8;
                            for pixel in now.as_chunks_mut::<4>().0 {
                                let channels = pixel[..3].iter_mut();
                                let hit = channels.filter(|v| within(f32::from(**v), limits));
                                hit.for_each(|v| *v = value);
                            }
                        }
                    }
                });
            }
            Pixels::Rgba8(now.into())
        }
    }
}

/// Both limits belong to it. What is not a number is never between two.
fn within(v: f32, [min, max]: [Option<f32>; 2]) -> bool {
    min.is_none_or(|min| v >= min) && max.is_none_or(|max| v <= max)
}

/// All that was set about one image.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adjustment {
    pub spacing: Option<HandSpacing>,
    /// In the order in which they were made.
    pub values: Arc<[ValueChange]>,
}

impl Adjustment {
    fn is_nothing(&self) -> bool {
        self.spacing.is_none() && self.values.is_empty()
    }

    fn header(&self, header: &mut FrameHeader) {
        if let Some(HandSpacing {
            spacing,
            at_detector,
        }) = self.spacing
        {
            header.geometry = None;
            header.pixel_spacing = Some(spacing);
            header.pixel_aspect = spacing[1] / spacing[0];
            header.spacing_at_detector = at_detector;
            header.by_hand = true;
        }
        header.changed |= !self.values.is_empty();
    }

    /// The image as it is set here.
    pub fn apply(&self, loaded: LoadedFrame) -> LoadedFrame {
        let mut header = FrameHeader::clone(&loaded.header);
        self.header(&mut header);
        let mut frame = loaded.frame;
        if let Some(by_hand) = self.spacing {
            frame.geometry = None;
            frame.pixel_spacing = Some(by_hand.spacing);
        }
        if !self.values.is_empty() {
            frame.pixels = changed(&frame.pixels, frame.width, &self.values);
        }
        LoadedFrame {
            overlays: loaded.overlays,
            overlay_error: loaded.overlay_error,
            film: loaded.film,
            ..LoadedFrame::new(frame, Arc::new(header))
        }
    }
}

/// On every picture of an image with other pixel values than its file.
pub const CHANGED: &str = "Pixel values changed by hand";

impl FrameHeader {
    /// What the user did to the image, a line for each. Empty for one as it is in its file, and
    /// [`CHANGED`] and [`Self::by_hand`] are not among them.
    pub fn done_to_it(&self) -> Vec<String> {
        let slab = self.slab.iter().map(|s| s.text());
        let joined = self
            .joined
            .iter()
            .flat_map(|j| j.words.lines().map(str::to_owned));
        let edits = self.edits.iter().flat_map(|e| e.lines());
        slab.chain(joined).chain(edits).collect()
    }

    /// What has to stand behind a length that was measured with its spacing. Begins with a
    /// space, or is empty.
    pub fn about_lengths(&self) -> &'static str {
        match (self.spacing_at_detector, self.by_hand) {
            (false, false) => "",
            (true, false) => " at the detector",
            (false, true) => " calibrated by hand",
            (true, true) => " at the detector, calibrated by hand",
        }
    }
}

type Settings = Box<dyn Fn(&FrameRef, &FrameHeader) -> Adjustment + Send + Sync>;

/// Frames of another source as somebody has adjusted them. After a change
/// [`crate::FrameLoader::reload`] has to be called.
pub struct AdjustedSource<S> {
    source: S,
    settings: Settings,
}

impl<S: FrameSource> AdjustedSource<S> {
    /// `settings` gets the header as the file has it, and is called for every frame that is
    /// read.
    pub fn new(
        source: S,
        settings: impl Fn(&FrameRef, &FrameHeader) -> Adjustment + Send + Sync + 'static,
    ) -> Self {
        let settings = Box::new(settings);
        Self { source, settings }
    }
}

impl<S: FrameSource> FrameSource for AdjustedSource<S> {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        let mut header = self.source.header(frame)?;
        (self.settings)(frame, &header).header(&mut header);
        Ok(header)
    }

    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        let loaded = self.source.decode(frame, cancel)?;
        let adjustment = (self.settings)(frame, &loaded.header);
        if adjustment.is_nothing() {
            return Ok(loaded);
        }
        cancel.check()?;
        Ok(adjustment.apply(loaded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_types::{Frame, PlaneGeometry, VoiFunction};

    struct Fixed(Pixels);

    impl FrameSource for Fixed {
        fn header(&self, _: &FrameRef) -> Result<FrameHeader, LoadError> {
            Ok(FrameHeader {
                width: 3,
                height: 2,
                geometry: Some(PLANE),
                pixel_spacing: Some([0.5, 0.5]),
                ..FrameHeader::default()
            })
        }

        fn decode(&self, f: &FrameRef, _: &CancelToken) -> Result<LoadedFrame, LoadError> {
            let frame = Frame {
                width: 3,
                height: 2,
                pixels: self.0.clone(),
                inverted: false,
                geometry: Some(PLANE),
                pixel_spacing: Some([0.5, 0.5]),
                default_window: None,
                voi_function: VoiFunction::Linear,
                voi_lut: None,
            };
            Ok(LoadedFrame::new(frame, Arc::new(self.header(f)?)))
        }
    }

    const PLANE: PlaneGeometry = PlaneGeometry {
        origin: [0.0; 3],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 0.5,
        row_spacing: 0.5,
    };
    const VALUES: [f32; 6] = [1.5, -2.0, 3.0, f32::NAN, 5.25, -0.0];

    fn load(pixels: Pixels, adjustment: Adjustment) -> LoadedFrame {
        let source = AdjustedSource::new(Fixed(pixels), move |_, _| adjustment.clone());
        let frame = FrameRef {
            path: "a".into(),
            frame: 0,
        };
        let loaded = source.decode(&frame, &CancelToken::default()).unwrap();
        // Both ways to a header say the same.
        assert_eq!(source.header(&frame).unwrap(), *loaded.header);
        loaded
    }

    fn values(changes: &[ValueChange]) -> Vec<u32> {
        let adjustment = Adjustment {
            values: changes.into(),
            ..Adjustment::default()
        };
        let loaded = load(Pixels::Gray(VALUES.to_vec().into()), adjustment);
        assert_eq!(loaded.header.changed, !changes.is_empty());
        match &loaded.frame.pixels {
            Pixels::Gray(v) => v.iter().map(|v| v.to_bits()).collect(),
            Pixels::Rgba8(_) => panic!(),
        }
    }

    fn bits(v: [f32; 6]) -> Vec<u32> {
        v.iter().map(|v| v.to_bits()).collect()
    }

    fn region(inside: [u8; 6]) -> Arc<Region> {
        Arc::new(Region::of(3, &inside.map(|v| v == 1)))
    }

    fn set(place: Place, value: f32, limits: [Option<f32>; 2]) -> ValueChange {
        let work = Work::Set { value, limits };
        ValueChange { place, work }
    }

    #[test]
    fn inside_outside_and_limits() {
        const N: f32 = f32::NAN;
        let r = || region([0, 1, 1, 1, 0, 0]);
        let one = |place, limits| values(&[set(place, 9.0, limits)]);
        let none = [None, None];
        assert_eq!(one(Place::Everywhere, none), bits([9.0; 6]));
        assert_eq!(
            one(Place::Inside(r()), none),
            bits([1.5, 9.0, 9.0, 9.0, 5.25, -0.0])
        );
        assert_eq!(
            one(Place::Outside(r()), none),
            bits([9.0, -2.0, 3.0, N, 9.0, 9.0])
        );
        // Both limits are included.
        let limits = [Some(-2.0), Some(3.0)];
        assert_eq!(
            one(Place::Everywhere, limits),
            bits([9.0, 9.0, 9.0, N, 5.25, 9.0])
        );
        assert_eq!(
            one(Place::Inside(r()), [Some(0.0), None]),
            bits([1.5, -2.0, 9.0, N, 5.25, -0.0])
        );
        assert_eq!(
            one(Place::Outside(r()), [None, Some(0.0)]),
            bits([1.5, -2.0, 3.0, N, 5.25, 9.0])
        );
    }

    #[test]
    fn restoring_brings_every_bit_back() {
        let (small, large) = (region([0, 1, 0, 0, 1, 0]), region([1, 1, 0, 1, 1, 1]));
        let erase = set(Place::Inside(large.clone()), -1000.0, [None, None]);
        let restore = |r: &Arc<Region>| ValueChange {
            place: Place::Inside(Arc::clone(r)),
            work: Work::Restore,
        };
        let erased = with_change(&[], erase.clone());
        let e = -1000.0;
        assert_eq!(values(&erased), bits([e, e, 3.0, e, e, e]));
        let part = with_change(&erased, restore(&small));
        assert_eq!(values(&part), bits([e, -2.0, 3.0, e, 5.25, e]));
        let all = with_change(&part, restore(&large));
        // Nothing is left of it, so the image is not a changed one.
        assert_eq!(all, []);
        assert_eq!(values(&all), bits(VALUES));
        // What lies elsewhere stays.
        let outside = set(Place::Outside(large.clone()), 7.0, [None, None]);
        let both = with_change(&erased, outside);
        let back = with_change(&both, restore(&large));
        assert_eq!(values(&back), bits([1.5, -2.0, 7.0, f32::NAN, 5.25, -0.0]));
        let everywhere = ValueChange {
            place: Place::Everywhere,
            work: Work::Restore,
        };
        assert_eq!(with_change(&back, everywhere), []);
        // Restoring what was never changed is no change.
        assert_eq!(with_change(&[], restore(&small)), []);
    }

    #[test]
    fn colour_by_channel() {
        let pixels = Pixels::Rgba8([10, 200, 30, 255].repeat(6).into());
        let change = set(
            Place::Inside(region([1, 0, 0, 0, 0, 0])),
            300.0,
            [Some(20.0), None],
        );
        let adjustment = Adjustment {
            values: [change].into(),
            ..Adjustment::default()
        };
        let loaded = load(pixels, adjustment);
        let Pixels::Rgba8(v) = &loaded.frame.pixels else {
            panic!()
        };
        assert_eq!(v[..8], [10, 255, 255, 255, 10, 200, 30, 255]);
    }

    #[test]
    fn a_size_by_hand_takes_the_position() {
        let spacing = HandSpacing {
            spacing: [0.2, 0.3],
            at_detector: true,
        };
        let adjustment = Adjustment {
            spacing: Some(spacing),
            ..Adjustment::default()
        };
        let loaded = load(Pixels::Gray(VALUES.to_vec().into()), adjustment);
        let (h, f) = (&loaded.header, &loaded.frame);
        assert!(h.by_hand && h.spacing_at_detector && !h.changed);
        assert_eq!((h.geometry, f.geometry), (None, None));
        assert_eq!(
            (h.pixel_spacing, f.pixel_spacing),
            (Some([0.2, 0.3]), Some([0.2, 0.3]))
        );
        assert!((h.pixel_aspect - 1.5).abs() < 1e-12);
    }
}
