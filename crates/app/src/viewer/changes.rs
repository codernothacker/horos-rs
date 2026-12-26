//! What the user does to the images of a tile: colours to grey and back, a mask taken off,
//! filters, another place in the patient. The files stay as they are.

use super::flat::Flat;
use super::less::{How, Mode, SavedLess};
use super::made::Recipe;
use super::shutter::Shutters;
use super::tile::Content;
use super::{StudyView, Tile};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_engine::{
    Channel, Command, Edits, Focus, FrameHeader, FrameLoader, JoinedHow, Kernel, Mask, Series,
    SeriesGeometry, Subtraction, Tint, WindowChoice, Windowing,
};
use viewer_library::ImageId;
use viewer_types::{FrameRef, Vec3, Window};

/// Everything that can be done to the images of a series.
#[derive(Default)]
pub struct Changes {
    pub gray: Option<Channel>,
    pub tint: Option<Tint>,
    pub filter: Option<Arc<Kernel>>,
    /// Only this image has the filter.
    pub filter_only: Option<FrameRef>,
    pub mask: Option<MaskImage>,
    pub moved: Option<Vec3>,
    pub file_unit: bool,
    pub without_lut: bool,
    pub flat: Option<Flat>,
    /// As soon as the series on top is there.
    pub flatten: bool,
    /// The series on top is taken off, or joined in another way.
    pub less: Option<How>,
    /// It covers and changes no value.
    pub shutter: Shutters,
}

/// It stays in memory while others are shown.
pub struct MaskImage {
    pub source: FrameRef,
    pub series: Series,
    pub how: Subtraction,
}

/// What the numbers mean. When this changes, the window of the user has no meaning any more.
/// SUV or the unit of the file is not among it: that is only how the same values are written.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Meaning {
    gray: Option<Channel>,
    subtracted: bool,
    joined: Option<JoinedHow>,
    tinted: bool,
    without_lut: bool,
}

impl Meaning {
    /// Of the image on the screen, which can be that of before a change.
    fn of(header: &FrameHeader) -> Self {
        let edits = header.edits.as_deref();
        Self {
            gray: edits.and_then(|e| e.gray),
            subtracted: edits.is_some_and(|e| e.mask.is_some()),
            joined: header.joined.as_ref().map(|j| j.how),
            tinted: edits.is_some_and(|e| e.tint.is_some()),
            without_lut: edits.is_some_and(|e| e.without_lut),
        }
    }
}

/// The window of values that are not on the screen now.
#[derive(Clone)]
pub(super) struct KeptWindow {
    of: Meaning,
    choice: WindowChoice,
    /// What [`WindowChoice::Default`] stood for. It is that of the image which the series was
    /// opened with, and not of the one on the screen.
    begins_with: Option<Windowing>,
}

/// In the files of the program. Images are named by their numbers in the library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedChanges {
    gray: Option<String>,
    /// The colour, and centre and width of the window that it was made with.
    tint: Option<(String, f64, f64)>,
    filter: Option<Kernel>,
    filter_only: Option<(i64, u32)>,
    /// The image, how much of it, and its shift to the right and down.
    mask: Option<((i64, u32), f64, [f64; 2])>,
    moved: Option<Vec3>,
    file_unit: bool,
    flat: bool,
    less: SavedLess,
    pub shutter: Shutters,
}

impl SavedChanges {
    /// In a few words. `None` when the pixels are not changed.
    pub fn told(&self) -> Option<String> {
        let mut all = Vec::new();
        if self.flat {
            all.push("flattened fusion");
        }
        if let Some(how) = self.less.how() {
            all.push(match how.mode {
                Mode::Less => "subtraction of a series",
                Mode::Times => "multiplication by a series",
                Mode::Colour(..) => "a series as a colour",
            });
        }
        if self.gray.is_some() || self.tint.is_some() {
            all.push("converted colours");
        }
        if self.mask.is_some() {
            all.push("subtraction");
        }
        if self.filter.is_some() {
            all.push("filter");
        }
        (!all.is_empty()).then(|| all.join(", "))
    }

    /// It needs the values of another series.
    pub fn joins(&self) -> bool {
        self.flat || self.less.how().is_some()
    }

    /// The image of the mask, and the only one with the filter.
    pub fn images(&self) -> [Option<(i64, u32)>; 2] {
        [self.mask.as_ref().map(|m| m.0), self.filter_only]
    }

    /// For images away from the screen. `mask` is the number of its image, from 1.
    pub fn edits(&self, mask: Option<usize>) -> Edits {
        let good = |v: &f64| v.is_finite();
        let how = self.mask.as_ref().map(|(_, part, shift)| Subtraction {
            part: *part,
            shift: *shift,
        });
        let how = how.filter(|h| good(&h.part) && h.shift.iter().all(good));
        Edits {
            gray: self.gray.as_deref().and_then(channel),
            mask: how.zip(mask).map(|(how, image)| Mask { image, how }),
            tint: self.tint(),
            filter: self
                .filter
                .clone()
                .filter(|k| k.check().is_ok())
                .map(Arc::new),
            moved: self.moved.filter(|m| m.iter().all(good)),
            without_lut: false,
            file_unit: self.file_unit,
        }
    }

    fn tint(&self) -> Option<Tint> {
        let (name, center, width) = self.tint.as_ref()?;
        let fine = center.is_finite() && width.is_finite() && *width > 0.0;
        fine.then_some(Tint {
            channel: channel(name)?,
            window: Window {
                center: *center,
                width: *width,
            },
        })
    }
}

fn channel(name: &str) -> Option<Channel> {
    Channel::ALL.into_iter().find(|c| c.name() == name)
}

impl Content {
    /// What the image at a place is made of.
    pub(super) fn recipe(&self, index: usize) -> Recipe {
        let c = &self.changes;
        let here = || self.series.frame_ref(index);
        let filtered = c.filter_only.is_none() || c.filter_only.as_ref() == here();
        let mask = c.mask.as_ref().map(|m| Mask {
            image: self.key_images.find(&m.source).map_or(0, |f| f.0),
            how: m.how,
        });
        Recipe {
            slab: self.slab,
            edits: Edits {
                gray: c.gray,
                mask,
                tint: c.tint,
                filter: c.filter.clone().filter(|_| filtered),
                moved: c.moved,
                without_lut: c.without_lut,
                file_unit: c.file_unit,
            },
            flat: c.flat.clone(),
            less: self.less_ready(),
        }
    }

    /// What changes the values of the images on the screen, in words.
    pub fn told(&self) -> Option<String> {
        self.save_changes().told()
    }

    /// Something of the images on the screen is not as in the files.
    pub fn is_changed(&self) -> bool {
        let c = &self.changes;
        c.gray.is_some()
            || c.tint.is_some()
            || c.filter.is_some()
            || c.mask.is_some()
            || c.moved.is_some()
            || c.file_unit
            || c.flat.is_some()
            || c.less.is_some()
    }

    /// Of the file, as far as it is known.
    pub fn has_colours(&self) -> Option<bool> {
        Some(self.file_header()?.color)
    }

    /// Of the file of the current image, if it can be read.
    pub fn file_header(&self) -> Option<Arc<FrameHeader>> {
        self.series.header(self.viewport.state().frame)?.ok()
    }

    /// The same with the place and the unit that the user has chosen.
    pub fn header(&self) -> Option<Arc<FrameHeader>> {
        let mut header = self.file_header()?;
        let c = &self.changes;
        if c.moved.is_some() || c.file_unit || c.gray.is_some() || c.tint.is_some() {
            let new = Arc::make_mut(&mut header);
            if let (Some(plane), Some(by)) = (&mut new.geometry, c.moved) {
                *plane = viewer_engine::moved_plane(plane, by);
            }
            new.suv_factor = new.suv_factor.filter(|_| !c.file_unit);
            new.color = match (new.color, c.gray, c.tint) {
                (true, Some(_), None) => false,
                (_, _, Some(_)) => true,
                (color, ..) => color,
            };
        }
        Some(header)
    }

    pub fn geometry(&self) -> Arc<SeriesGeometry> {
        let geometry = self.series.geometry();
        match self.changes.moved {
            Some(by) => Arc::new(SeriesGeometry::clone(&geometry).moved(by)),
            None => geometry,
        }
    }

    /// The user looks at other values, and the window of before would show nothing of them.
    /// Going back brings it back.
    pub(super) fn follow_meaning(&mut self) {
        let now = self.shown();
        let now = now.map(|(_, f)| Meaning::of(&f.header));
        let Some(now) = now.filter(|now| Some(*now) != self.meaning) else {
            return;
        };
        let waits = self.changes.less.is_some() || self.changes.flatten;
        if self.meaning.is_none() && waits && now.joined.is_none() {
            // The window of a view that came back is for the image with the other series.
            return;
        }
        let choice = self.viewport.state().window;
        let old = self.meaning.replace(now);
        if old.is_none() && now.joined.is_some() {
            self.viewport.change_values(None);
        }
        if let Some(old) = old {
            let kept = self.windows.iter().find(|w| w.of == now);
            let (choice_then, begins_with) = kept.map(|w| (w.choice, w.begins_with)).unzip();
            let begins_with = self.viewport.change_values(begins_with.flatten());
            self.windows.retain(|w| w.of != old);
            self.windows.push(KeptWindow {
                of: old,
                choice,
                begins_with,
            });
            let command = Command::SetWindow(choice_then.unwrap_or(WindowChoice::Default));
            // It needs an image for this, and that one says the window of the series.
            if let Some((_, frame)) = self.shown() {
                let info = viewer_engine::ImageInfo::of(frame);
                self.viewport.set_image(info);
            }
            self.viewport.apply_unrecorded(command);
        }
    }

    // Filters

    /// `one` is for the current image alone.
    pub fn set_filter(&mut self, filter: Option<Kernel>, one: bool) {
        let here = self.source().filter(|_| one).cloned();
        self.changes.filter_only = here.filter(|_| filter.is_some());
        self.changes.filter = filter.map(Arc::new);
    }

    pub fn filter(&self) -> Option<&Kernel> {
        self.changes.filter.as_deref()
    }

    pub fn filters_one(&self) -> bool {
        self.changes.filter_only.is_some()
    }

    // Subtraction

    /// All images have to be of one kind and size, which is known when they are read.
    pub fn can_subtract(&self) -> bool {
        let color = self.has_colours().unwrap_or(true) && self.changes.gray.is_none();
        self.viewport.frame_count() > 1 && !color && !self.is_collected()
    }

    /// From several series. None of them is taken off another.
    fn is_collected(&self) -> bool {
        super::arranged::is_mixed(self.row.id)
    }

    /// The current image, or the second one of the series at first, as in Horos.
    pub fn set_mask(&mut self, image: usize, loader: &FrameLoader) {
        let source = self.series.frame_ref(image).cloned();
        let Some(source) = source.filter(|_| !self.is_collected()) else {
            return;
        };
        self.changes.less = None;
        let how = self.changes.mask.as_ref().map(|m| m.how);
        self.changes.mask = Some(MaskImage::new(source, how.unwrap_or_default(), loader));
    }

    pub fn end_subtraction(&mut self) {
        self.changes.mask = None;
    }

    /// The number of the mask, from 1.
    pub fn subtraction(&self) -> Option<(usize, Subtraction)> {
        let mask = self.changes.mask.as_ref()?;
        Some((self.key_images.find(&mask.source)?.0, mask.how))
    }

    pub fn set_subtraction(&mut self, how: Subtraction) {
        if let Some(mask) = &mut self.changes.mask {
            mask.how = how;
        }
    }

    // Colours

    pub fn set_gray(&mut self, channel: Option<Channel>) {
        self.changes.gray = channel;
        self.changes.tint = None;
    }

    /// With the window that is on the screen.
    pub fn set_colour(&mut self, channel: Option<Channel>) {
        let window = self.changes.tint.map(|t| t.window).or_else(|| {
            let windowing: Windowing = self.viewport.windowing()?;
            Some(windowing.to_exact().window)
        });
        let window = window.unwrap_or(Window {
            center: 127.5,
            width: 255.0,
        });
        self.changes.tint = channel.map(|channel| Tint { channel, window });
    }

    /// "Convert from/to SUV": a PET is in SUV here where the file allows it.
    pub fn in_file_unit(&mut self, on: bool) {
        self.changes.file_unit = on;
    }

    // The place

    pub fn move_to(&mut self, by: Vec3) {
        self.changes.moved = (by != [0.0; 3]).then_some(by);
        // The others look where it is now.
        self.changed.frame = true;
    }

    // Fusion

    /// Takes over the fusion as it is on the screen, or ends that.
    pub fn set_flat(&mut self, on: bool) {
        self.changes.flatten = on;
        self.changes.flat = None;
        self.changes.less = self.changes.less.filter(|_| !on);
        self.flatten_when_ready();
    }

    pub(super) fn flatten_when_ready(&mut self) {
        if self.over.is_none() {
            (self.changes.flat, self.changes.flatten) = (None, false);
            self.changes.less = None;
        }
        self.take_windows();
        if self.changes.flatten
            && self.changes.flat.is_none()
            && self.shown().is_some()
            && let Some(over) = &self.over
        {
            self.changes.flat = Flat::of(self, over);
        }
    }

    pub fn is_flat(&self) -> bool {
        self.changes.flatten
    }

    // In the files of the program

    fn image_of(&self, source: &FrameRef) -> Option<(i64, u32)> {
        let (_, entry) = self.key_images.find(source)?;
        Some((entry.image.0, entry.source.frame))
    }

    pub(super) fn save_changes(&self) -> SavedChanges {
        let c = &self.changes;
        SavedChanges {
            gray: c.gray.map(|c| c.name().into()),
            tint: c.tint.map(|t| {
                let name = t.channel.name().into();
                (name, t.window.center, t.window.width)
            }),
            filter: c.filter.as_deref().cloned(),
            filter_only: c.filter_only.as_ref().and_then(|s| self.image_of(s)),
            mask: c.mask.as_ref().and_then(|m| {
                let image = self.image_of(&m.source)?;
                Some((image, m.how.part, m.how.shift))
            }),
            moved: c.moved,
            file_unit: c.file_unit,
            flat: c.flatten,
            less: SavedLess::new(c.less),
            shutter: c.shutter.clone(),
        }
    }

    pub(super) fn restore_changes(&mut self, saved: &SavedChanges, loader: &FrameLoader) {
        let source = |(image, frame): (i64, u32)| self.key_images.source_of(ImageId(image), frame);
        let one = saved.filter_only.map(source);
        let filter = saved.filter.clone().filter(|k| k.check().is_ok());
        let good = |v: &f64| v.is_finite();
        let mask = saved.mask.as_ref().and_then(|(image, part, shift)| {
            let how = Subtraction {
                part: *part,
                shift: *shift,
            };
            let fine = !self.is_collected() && good(part) && shift.iter().all(good);
            fine.then_some(MaskImage::new(source(*image)?, how, loader))
        });
        self.changes = Changes {
            gray: saved.gray.as_deref().and_then(channel),
            tint: saved.tint(),
            // Its image can be gone, and then the others must not get the filter.
            filter: filter.filter(|_| one != Some(None)).map(Arc::new),
            filter_only: one.flatten(),
            mask,
            moved: saved.moved.filter(|m| m.iter().all(good)),
            file_unit: saved.file_unit,
            without_lut: self.changes.without_lut,
            flat: None,
            flatten: saved.flat,
            less: saved.less.how(),
            shutter: saved.shutter.clone(),
        };
    }
}

impl MaskImage {
    fn new(source: FrameRef, how: Subtraction, loader: &FrameLoader) -> Self {
        let series = loader.open(vec![source.clone()]);
        series.set_focus(Focus {
            first: 0,
            count: 1,
            direction: 0,
            wrap: false,
        });
        Self {
            source,
            series,
            how,
        }
    }
}

/// Said where series are opened in MPR and 3D, when their images are changed in a view.
pub const ORIGINALS: &str =
    "MPR and 3D use the images of the files, without the changes made in the view";

impl StudyView {
    /// A series is to be opened in MPR or 3D, and the active view has it with changes.
    pub fn changes_before(&self, command: &crate::feature::Command) -> bool {
        use crate::feature::Command as C;
        let series = match command {
            C::OpenSeries(series) | C::OpenRendering(series) => *series,
            C::OpenPlanes(planes) | C::OpenVolume(planes, _) => planes.series,
            _ => return false,
        };
        let same = |c: &Content| c.row.id == series && c.is_changed();
        self.active().is_some_and(same)
    }

    /// "Use VOI LUT" is for all images.
    pub(super) fn use_voi_lut(&mut self, on: bool) {
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.changes.without_lut = !on;
        }
    }

    /// For the tests and `--flow`.
    #[allow(dead_code)]
    pub fn content_in(&mut self, tile: usize) -> Result<&mut Content, String> {
        let content = self.tiles.get_mut(tile).and_then(Tile::content_mut);
        content.ok_or_else(|| "no open series".into())
    }
}
