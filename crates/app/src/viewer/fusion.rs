//! Fusion: another series laid over the images of a tile, for example PET on CT.

use super::cell::Cell;
use super::less::Mode;
use super::marked::Marked;
use super::pet::PetDefaults;
use super::tile::{Content, Tile};
use super::{Answer, StudyView, is_shown};
use crate::feature::Planes;
use crate::mpr::look::{
    Look, SavedLook, first_opacity, is_pet_over_ct, notes, opacity_text, reading, short_notes,
    unit_of,
};
use crate::roi::Fused;
use crate::tasks::{Bus, Message, Services};
use crate::theme;
use eframe::egui::{self, Color32, Pos2, Ui, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use viewer_engine::{
    Clut, FrameHeader, Refusal, SeriesGeometry, SpaceRules, WindowChoice, moved_plane,
};
use viewer_library::{FrameEntry, PatientId, SeriesId, SeriesRow};
use viewer_mpr::{BuildOptions, Job, SeriesFrames, SeriesVolume, View, slice_for};
use viewer_types::{Frame, FrameRef, PlaneGeometry, Vec3};

/// A series over the images of a tile.
pub struct Over {
    pub row: SeriesRow,
    /// None until its values are there.
    pub look: Option<Look>,
    /// For when they are.
    saved: Option<SavedLook>,
    /// 0 to 1.
    pub opacity: f32,
    /// A drag with the window tool changes the window of this one.
    pub own_window: bool,
    /// The user has said that the series fit although the files do not.
    by_choice: bool,
    /// Moved in the patient by the user, mm.
    pub moved: Vec3,
    pet_over_ct: bool,
    /// Nobody has changed its look yet, and the settings for PET were not used.
    is_new: bool,
    stage: Stage,
}

enum Stage {
    /// The list of its images is being read, with this number.
    Asked(u64),
    Found(Vec<FrameRef>),
    Reading(Job<SeriesVolume>),
    Ready(Arc<SeriesVolume>),
    Failed(String),
}

/// In the files of the program.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedOver {
    series: i64,
    look: Option<SavedLook>,
    opacity: Option<f32>,
    own_window: bool,
    by_choice: bool,
    moved: Vec3,
}

impl SavedOver {
    pub fn series(&self) -> SeriesId {
        SeriesId(self.series)
    }
}

impl Over {
    /// The value under the pointer.
    pub(super) fn probe(&self, cell: &Cell, pixel: [f64; 2]) -> Option<String> {
        let value = cell.slice()?.reading(pixel)?;
        Some(format!("{} {value}", self.row.modality))
    }

    pub fn save(&self) -> SavedOver {
        SavedOver {
            series: self.row.id.0,
            look: self.look.as_ref().map(Look::save).or(self.saved.clone()),
            opacity: Some(self.opacity),
            own_window: self.own_window,
            by_choice: self.by_choice,
            moved: self.moved,
        }
    }

    /// As it is called on the image, without the patient.
    pub fn name(&self) -> String {
        name(&self.row)
    }

    pub fn volume(&self) -> Option<&Arc<SeriesVolume>> {
        match &self.stage {
            Stage::Ready(volume) => Some(volume),
            _ => None,
        }
    }

    /// Why there is no volume.
    pub fn trouble(&self) -> Option<&str> {
        match &self.stage {
            Stage::Failed(why) => Some(why),
            _ => None,
        }
    }

    /// Nothing more will change without the user.
    pub fn settled(&self) -> bool {
        matches!(self.stage, Stage::Ready(_) | Stage::Failed(_))
    }

    pub(super) fn begin_as_pet(&mut self, pet: &PetDefaults) {
        let Stage::Ready(volume) = &self.stage else {
            return;
        };
        if let Some(look) = self.look.as_mut()
            && std::mem::take(&mut self.is_new)
        {
            pet.begin(look, volume, true);
        } else if let Some(look) = &mut self.look {
            look.least = pet.least_of(volume);
        }
    }

    fn ready(&mut self, volume: Arc<SeriesVolume>) {
        let mut look = Look::on_top(&volume, self.pet_over_ct);
        self.is_new = true;
        if let Some(saved) = self.saved.take() {
            look.restore(&saved);
            self.is_new = false;
        }
        self.look = Some(look);
        self.stage = Stage::Ready(volume);
    }

    /// What a cell needs to draw it.
    pub fn wanted(&self) -> Option<Wanted> {
        let look = self.look.as_ref()?;
        let volume = self.volume()?;
        Some(Wanted {
            white: look.outside_is_high(volume.inverted()),
            volume: Arc::clone(volume),
            by_choice: self.by_choice,
            moved: self.moved,
        })
    }
}

pub fn name(row: &SeriesRow) -> String {
    let about = match (row.description.trim(), row.series_number) {
        ("", Some(number)) => format!("series {number}"),
        ("", None) => "series".into(),
        // It says so itself.
        (text, _) if text.eq_ignore_ascii_case(row.modality.trim()) => return text.into(),
        (text, _) => text.into(),
    };
    format!("{} {about}", row.modality).trim().to_owned()
}

/// A volume to be laid over an image.
#[derive(Clone)]
pub struct Wanted {
    pub volume: Arc<SeriesVolume>,
    /// Large values are transparent instead of small ones.
    white: bool,
    by_choice: bool,
    moved: Vec3,
}

impl PartialEq for Wanted {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.volume, &other.volume)
            && (self.by_choice, self.moved) == (other.by_choice, other.moved)
    }
}

impl std::fmt::Debug for Wanted {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Wanted")
    }
}

impl Wanted {
    pub fn moved_by(&self) -> Option<Vec3> {
        (self.moved != [0.0; 3]).then_some(self.moved)
    }

    /// The values at the pixels of an image, not a number where the volume has none, and with
    /// what speaks against it although the user wants it. `alike` is only where the pixels of
    /// both are of the same size and direction.
    pub fn values(
        &self,
        of: &FrameHeader,
        size: [u32; 2],
        alike: bool,
    ) -> Result<(Vec<f32>, Option<Refusal>), String> {
        let space = SeriesGeometry {
            study_uid: of.file.study_uid.clone(),
            frame_of_reference_uid: of.file.frame_of_reference_uid.clone(),
            slices: Vec::new(),
        };
        let refusal = SpaceRules::default().check(&space, &self.volume.space());
        let refusal = refusal.err();
        if let Some(refusal) = refusal.filter(|_| !self.by_choice) {
            return Err(refusal.to_string());
        }
        let plane = of.geometry.ok_or("The place of this image is not known.")?;
        let grid = self.volume.grid();
        let first = grid.first_slice();
        let along = |a: Vec3, b: Vec3| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>().abs();
        // A tenth of a pixel at the edge of 500.
        let same = |a, b| along(a, b) > 1.0 - 2e-8;
        if alike && !(same(plane.row_dir, first.row_dir) && same(plane.col_dir, first.col_dir)) {
            return Err("The images of the two series lie at an angle to each other.".into());
        }
        let differ = super::less::differ;
        let sizes = differ("The pixels", plane.col_spacing, first.col_spacing)
            .or_else(|| differ("The pixels", plane.row_spacing, first.row_spacing));
        if let Some(why) = sizes.filter(|_| alike) {
            return Err(format!("{why}."));
        }
        // Where the volume is moved to the right, the image is further left in it.
        let geometry = moved_plane(&plane, self.moved.map(|v| -v));
        let slab = crate::mpr::gpu::slab(viewer_mpr::Slab {
            mode: viewer_mpr::SlabMode::Mean,
            thickness: 0.0,
            samples: viewer_mpr::slab_samples(grid, geometry.normal(), 0.0),
        });
        let plane = viewer_render::ReslicePlane { geometry, size };
        let values =
            viewer_render::reference::reslice(self.volume.volume(), &plane, &slab, f32::NAN);
        let values: Vec<f32> = values
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|v| v as f32)
            .collect();
        if values.iter().all(|v| v.is_nan()) {
            let whole = [of.width, of.height];
            if size != whole {
                // A corner alone, asked for the header only. The rest can be covered.
                self.values(of, whole, alike)?;
                return Ok((values, refusal));
            }
            return Err(super::less::BEYOND.into());
        }
        Ok((values, refusal))
    }
}

/// The part of the volume in the plane of one image.
pub struct Slice {
    of: Arc<FrameHeader>,
    volume: Arc<SeriesVolume>,
    white: bool,
    by_choice: bool,
    moved: Vec3,
    /// The plane of the image in the space of the volume. In the middle of a thick slab.
    plane: Option<PlaneGeometry>,
    /// Why the files say that they do not fit.
    refusal: Option<Refusal>,
    /// None when the volume does not reach the image.
    pub frame: Option<Frame>,
}

/// What is seen of the volume on one image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Laid {
    Shown,
    /// By the choice of the user.
    Despite(Refusal),
    /// Not without that choice.
    Refused(Refusal),
    /// The volume ends before this image.
    Beyond,
    /// Nobody knows where the image is.
    NoPlace,
}

impl Slice {
    pub fn new(of: &Arc<FrameHeader>, wanted: &Wanted) -> Self {
        let space = SeriesGeometry {
            study_uid: of.file.study_uid.clone(),
            frame_of_reference_uid: of.file.frame_of_reference_uid.clone(),
            slices: Vec::new(),
        };
        let refusal = SpaceRules::default().check(&space, &wanted.volume.space());
        let refusal = refusal.err();
        let mut plane = of.geometry;
        if let Some(plane) = &mut plane
            && let Some(last) = of.slab.as_ref().and_then(|s| s.last.as_ref())
        {
            for (at, to) in plane.origin.iter_mut().zip(last.origin) {
                *at += (to - *at) / 2.0;
            }
        }
        // Where the volume is moved to the right, the image is further left in it.
        let plane = plane.map(|p| moved_plane(&p, wanted.moved.map(|v| -v)));
        let outside = if wanted.white { 1e30 } else { -1e30 };
        let allowed = refusal.is_none() || wanted.by_choice;
        let frame = plane.filter(|_| allowed);
        let frame =
            frame.and_then(|p| slice_for(&wanted.volume, &p, [of.width, of.height], outside));
        Self {
            of: Arc::clone(of),
            volume: Arc::clone(&wanted.volume),
            white: wanted.white,
            by_choice: wanted.by_choice,
            moved: wanted.moved,
            plane,
            refusal,
            frame,
        }
    }

    pub fn is_of(&self, header: &Arc<FrameHeader>, wanted: &Wanted) -> bool {
        Arc::ptr_eq(&self.of, header)
            && Arc::ptr_eq(&self.volume, &wanted.volume)
            && (self.white, self.by_choice) == (wanted.white, wanted.by_choice)
            && self.moved == wanted.moved
    }

    pub fn plane(&self) -> Option<&PlaneGeometry> {
        self.plane.as_ref()
    }

    pub fn laid(&self) -> Laid {
        match (self.refusal, &self.plane, &self.frame) {
            (_, None, _) => Laid::NoPlace,
            (Some(refusal), ..) if !self.by_choice => Laid::Refused(refusal),
            (_, _, None) => Laid::Beyond,
            (Some(refusal), ..) => Laid::Despite(refusal),
            _ => Laid::Shown,
        }
    }

    /// For the ROIs on the image.
    pub fn fused(&self) -> Option<Fused> {
        let despite = match self.laid() {
            Laid::Shown => None,
            Laid::Despite(refusal) => Some(refusal),
            _ => return None,
        };
        Some(Fused::new(&self.volume, self.plane?, despite))
    }

    /// The value at a pixel of the image.
    fn reading(&self, pixel: [f64; 2]) -> Option<String> {
        if !matches!(self.laid(), Laid::Shown | Laid::Despite(_)) {
            return None;
        }
        let point = self.plane?.pixel_to_patient(pixel[0], pixel[1]);
        self.volume.sample(point).map(|s| reading(&s))
    }
}

/// A text on the image, and what the pointer says over it.
pub struct Mark {
    pub text: String,
    pub hint: String,
    pub color: Color32,
}

impl Mark {
    fn warning(text: String) -> Self {
        Self {
            hint: text.clone(),
            text,
            color: theme::WARN,
        }
    }
}

impl Content {
    /// The plane of the patient that is nearest to that of the current image.
    pub fn seen_from(&self) -> Option<View> {
        let normal = self.header()?.geometry?.normal().map(f64::abs);
        let main = (0..3).max_by(|a, b| normal[*a].total_cmp(&normal[*b]))?;
        Some([View::Sagittal, View::Coronal, View::Axial][main])
    }

    /// For MPR: the same series, place and window.
    pub fn planes(&self, view: Option<View>) -> Planes {
        // It works with the images of the files.
        let header = self.file_header();
        let middle = header.and_then(|h| {
            let pixel = [h.width, h.height].map(|n| (f64::from(n) - 1.0) / 2.0);
            Some(h.geometry?.pixel_to_patient(pixel[0], pixel[1]))
        });
        Planes {
            series: self.row.id,
            over: self.over.as_ref().map(|o| o.row.id),
            view,
            at: middle,
            window: self.viewport.windowing().filter(|_| !self.is_changed()),
            set: matches!(self.viewport.state().window, WindowChoice::Fixed(_)),
            colours: Some((
                match &self.viewport.state().clut {
                    Clut::Gray => None,
                    Clut::Named(name) => Some(name.clone()),
                },
                self.viewport.state().invert,
            )),
            look_on_top: self
                .over
                .as_ref()
                .and_then(|o| Some((o.look.as_ref()?.save(), o.opacity))),
        }
    }

    pub fn over(&self) -> Option<&Over> {
        self.over.as_ref()
    }

    pub fn over_mut(&mut self) -> Option<&mut Over> {
        self.over.as_mut()
    }

    /// The fusion of one image, all the time, also without annotations.
    pub(super) fn over_marks(&self, cell: &Cell) -> Vec<Mark> {
        let (Some(over), Some(shown)) = (&self.over, cell.on_screen()) else {
            return Vec::new();
        };
        let name = over.name();
        let volume = match &over.stage {
            Stage::Ready(volume) => volume,
            Stage::Failed(why) => {
                return vec![Mark::warning(format!("{name} is not laid over: {why}"))];
            }
            _ => return vec![Mark::warning(format!("Loading {name}"))],
        };
        if self.changes.less.is_some() {
            // The image says itself what was taken off.
            return Vec::new();
        }
        let (Some(slice), Some(look)) = (cell.slice(), &over.look) else {
            return Vec::new();
        };
        let why = match slice.laid() {
            Laid::Shown | Laid::Despite(_) => None,
            Laid::Refused(refusal) => Some(refusal.to_string()),
            Laid::Beyond => Some("it does not reach this image".into()),
            Laid::NoPlace if shown.frame.header.by_hand => Some(
                "the pixel size of this image was calibrated by hand, so it does not fit its \
                 position"
                    .into(),
            ),
            Laid::NoPlace => Some("the place of this image is not known".into()),
        };
        if let Some(why) = why.or_else(|| cell.slice_problem()) {
            return vec![Mark::warning(format!("{name} is not laid over: {why}"))];
        }
        let opacity = opacity_text(over.opacity, look);
        // Level and width stay on the line of their numbers.
        let window = unit_of(volume).window(look.window);
        let window = window.replace(' ', "\u{a0}").replace("\u{a0}WW", " WW");
        let middle = shown.frame.header.slab.as_ref().filter(|s| s.images > 1);
        let middle = middle.map_or("", |_| ", in the middle of the slab");
        let text = format!("{name} on top, {opacity}{middle}");
        let whole = format!("{text}\n{window}");
        let text = match self.is_flat() {
            true => format!("Flattened: {name} is in the pixels"),
            false => text,
        };
        let mut hint = vec![match self.is_flat() {
            true => text.clone(),
            false => whole,
        }];
        hint.extend(notes(volume));
        let hint = hint.join("\n");
        let mut marks = vec![Mark {
            text,
            hint: hint.clone(),
            color: theme::ANNOTATION,
        }];
        if over.moved != [0.0; 3] {
            let [x, y, z] = over.moved;
            let text = format!("{name} moved by hand: X {x:+.2}, Y {y:+.2}, Z {z:+.2} mm");
            marks.push(Mark {
                hint: format!("{text}\nMPR does not know of this."),
                text,
                color: theme::ANNOTATION,
            });
        }
        if let Laid::Despite(refusal) = slice.laid() {
            let text = format!("Fused by user choice: {refusal}");
            marks.push(Mark::warning(text));
        }
        let notes = short_notes(volume);
        if !notes.is_empty() {
            let text = format!("{}: {}", over.row.modality, notes.join(", "));
            marks.push(Mark {
                hint,
                ..Mark::warning(text)
            });
        }
        marks
    }

    /// The window of the series on top, for above that of the image.
    pub(super) fn window_on_top(&self, cell: &Cell) -> Option<String> {
        let over = self.over.as_ref()?;
        let laid = cell.slice()?.laid();
        let is_seen = matches!(laid, Laid::Shown | Laid::Despite(_));
        if !is_seen || self.is_flat() || self.changes.less.is_some() {
            return None;
        }
        let window = unit_of(over.volume()?).window(over.look.as_ref()?.window);
        Some(format!("{} {window}", over.row.modality))
    }

    /// The choice of the user is needed because of an image on the screen.
    fn asks(&self) -> Option<Refusal> {
        self.over.as_ref()?;
        self.cells().iter().find_map(|c| match c.slice()?.laid() {
            Laid::Refused(refusal) => Some(refusal),
            _ => None,
        })
    }
}

/// Volumes that are laid over images, shared by the tiles.
pub type Volumes = HashMap<SeriesId, Weak<SeriesVolume>>;

/// Of the images, when that is not the patient of the study that they are shown in. Values of
/// two patients never come into one image, whatever the user says. What the files say counts,
/// also for patients that were joined: a file or picture made of it names only one of them.
pub fn other_patient(row: &SeriesRow) -> Option<PatientId> {
    let from = row.merged_from.as_ref().filter(|m| m.other_patient);
    from.map(|m| m.study.patient_in_files)
}

/// Why two series are not laid over each other.
pub const PATIENTS: &str =
    "The files of the two series name different patients, or one with different names or IDs.";

/// What is to be done with it.
#[derive(Clone, Copy)]
enum Drop {
    Show,
    Fuse,
    Mpr,
    Join(Mode),
}

/// A series that was dropped on another one.
pub struct Dropped {
    tile: usize,
    series: SeriesId,
    at: Pos2,
    /// The click that opened the menu is not one beside it.
    new: bool,
}

impl StudyView {
    /// Series that can be laid over those of a tile. Only those of the same patient.
    pub fn fusable(&self, tile: usize) -> Vec<&SeriesRow> {
        let base = self.tiles.get(tile).and_then(Tile::content);
        let Some(base) = base.map(|c| &c.row) else {
            return Vec::new();
        };
        let mut all = self.series.iter();
        let patient = match Marked::of(base.id) {
            None => other_patient(base),
            Some((_, Some(within))) => match all.find(|s| s.id == within) {
                Some(row) => other_patient(row),
                None => return Vec::new(),
            },
            // Its images can be of all of them.
            Some((_, None)) if all.any(|s| other_patient(s).is_some()) => return Vec::new(),
            Some((_, None)) => None,
        };
        let fits = |s: &&SeriesRow| {
            s.id != base.id && s.frame_count > 1 && is_shown(s) && other_patient(s) == patient
        };
        self.series.iter().filter(fits).collect()
    }

    pub fn fuse(&mut self, tile: usize, series: SeriesId, services: Services) {
        let saved = SavedOver {
            series: series.0,
            ..SavedOver::default()
        };
        self.fuse_as(tile, saved, services);
    }

    pub(super) fn fuse_as(&mut self, tile: usize, saved: SavedOver, services: Services) {
        let id = saved.series();
        let row = self.fusable(tile).into_iter().find(|s| s.id == id).cloned();
        let Some(row) = row else {
            return;
        };
        let base = self.tiles.get(tile).and_then(Tile::content);
        let pet_over_ct = base.is_some_and(|c| is_pet_over_ct(&row.modality, &c.row.modality));
        self.requests += 1;
        let request = self.requests;
        let opacity = saved.opacity.filter(|o| (0.0..=1.0).contains(o));
        let mut over = Over {
            row,
            look: None,
            saved: saved.look,
            opacity: opacity.unwrap_or(first_opacity(pet_over_ct)),
            own_window: saved.own_window,
            by_choice: saved.by_choice,
            moved: saved.moved,
            pet_over_ct,
            is_new: false,
            stage: Stage::Asked(request),
        };
        if let Some(volume) = self.volumes.get(&id).and_then(Weak::upgrade) {
            over.ready(volume);
        } else {
            let (view, library) = (self.id, services.library.clone());
            services.tasks.query(move |bus: &Bus| {
                let frames = library.frame_entries(id).map_err(|e| e.to_string());
                bus.send(Message::View(view, Answer::Frames(request, frames)));
            });
        }
        if let Some(content) = self.tiles.get_mut(tile).and_then(Tile::content_mut) {
            content.over = Some(over);
        }
    }

    /// Lays the PET over the CT that it hangs beside, when both are there and the files say that
    /// they fit. Nothing is asked and nothing is said otherwise.
    pub(super) fn fuse_as_hung(&mut self, on: bool, services: Services) {
        let Some([ct, pet]) = self.hung.to_fuse.filter(|_| self.reading.is_none()) else {
            return;
        };
        let tile = |id| self.tiles.iter().position(|t| t.series() == Some(id));
        let (Some(below), Some(above)) = (tile(ct), tile(pet)) else {
            // Another series was put there.
            self.hung.to_fuse = None;
            return;
        };
        let content = |i: usize| self.tiles[i].content().filter(|c| c.is_placed());
        let (Some(a), Some(b)) = (content(below), content(above)) else {
            return;
        };
        let geometry = [a, b].map(|c| c.series.geometry());
        let normals = geometry.each_ref().map(|g| {
            let mut slices = g.slices.iter().flatten();
            slices.next().map(viewer_engine::Slice::normal)
        });
        let parallel = match normals {
            [Some(a), Some(b)] => {
                let along: f64 = a.iter().zip(b).map(|(a, b)| a * b).sum();
                along.abs() > 0.99
            }
            _ => false,
        };
        let one_space = SpaceRules::default().check(&geometry[0], &geometry[1]);
        let free = a.over().is_none();
        self.hung.to_fuse = None;
        if on && free && parallel && one_space.is_ok() {
            self.fuse(below, pet, services);
        }
    }

    pub fn end_fusion(&mut self, tile: usize) {
        if let Some(content) = self.tiles.get_mut(tile).and_then(Tile::content_mut) {
            content.over = None;
        }
    }

    /// Whether the list of images was for a fusion.
    pub(super) fn over_found(
        &mut self,
        request: u64,
        entries: &Result<Vec<FrameEntry>, String>,
    ) -> bool {
        let contents = self.tiles.iter_mut().filter_map(Tile::content_mut);
        let mut overs = contents.filter_map(Content::over_mut);
        let over = overs.find(|o| matches!(o.stage, Stage::Asked(r) if r == request));
        let Some(over) = over else {
            return false;
        };
        over.stage = match entries {
            Ok(entries) => Stage::Found(entries.iter().map(|e| e.source.clone()).collect()),
            Err(e) => Stage::Failed(e.clone()),
        };
        true
    }

    /// Builds the volumes. Once per frame.
    pub(super) fn build_overs(&mut self, ctx: &egui::Context, services: Services) {
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            let Some(over) = content.over_mut() else {
                continue;
            };
            match &mut over.stage {
                Stage::Found(frames) => {
                    let series = services.loader.open(std::mem::take(frames));
                    let frames = Arc::new(SeriesFrames::new(series));
                    let ctx = ctx.clone();
                    let wake = move || ctx.request_repaint();
                    let job = Job::volume(frames, BuildOptions::default(), wake);
                    over.stage = Stage::Reading(job);
                }
                Stage::Reading(job) => match job.poll() {
                    None => {}
                    Some(Ok(volume)) => {
                        let volume = Arc::new(volume);
                        self.volumes.insert(over.row.id, Arc::downgrade(&volume));
                        over.ready(volume);
                    }
                    Some(Err(e)) => over.stage = Stage::Failed(e.to_string()),
                },
                _ => {}
            }
        }
    }

    /// After images were added: a volume must not lack them.
    pub(super) fn renew_overs(&mut self, services: Services) {
        for tile in 0..self.tiles.len() {
            let over = self.tiles[tile].content().and_then(Content::over);
            let Some((id, count, saved)) = over.map(|o| (o.row.id, o.row.frame_count, o.save()))
            else {
                continue;
            };
            let mut fits = self.fusable(tile).into_iter();
            let now = fits.find(|s| s.id == id);
            if now.is_some_and(|s| s.frame_count == count) {
                continue;
            }
            self.volumes.remove(&id);
            self.end_fusion(tile);
            self.fuse_as(tile, saved, services);
        }
    }

    /// Asked over the images, because the user must not miss it.
    pub(super) fn fusion_question(&mut self, ui: &Ui) {
        let visible = |i: &usize| self.enlarged.is_none_or(|e| e == *i);
        let asks = |i: usize| {
            let content = self.tiles[i].content()?;
            let over = content.over()?;
            Some((i, content.asks()?, over.name(), name(&content.row)))
        };
        let asked = (0..self.tiles.len()).filter(visible).find_map(asks);
        let Some((tile, refusal, top, base)) = asked else {
            return;
        };
        let less = self.tiles[tile].content().and_then(Content::less);
        let (not_done, anyway, hint) = match less.map(|h| h.mode) {
            None => (
                "laid over",
                "Lay over anyway",
                "The images then stay marked as fused by your choice",
            ),
            Some(Mode::Less) => (
                "subtracted from",
                "Subtract anyway",
                "The images then stay marked as subtracted by your choice",
            ),
            Some(_) => (
                "joined with",
                "Join anyway",
                "The images then stay marked as joined by your choice",
            ),
        };
        let mut answer = None;
        egui::Modal::new(ui.scope_id().with("fusion")).show(ui.ctx(), |ui| {
            ui.set_max_width(460.0);
            ui.heading("These series may not fit");
            ui.add_space(4.0);
            ui.label(format!(
                "\"{top}\" was not {not_done} \"{base}\": {refusal}. What lies on top of each \
                 other in the picture may be at different places in the patient."
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(anyway).on_hover_text(hint).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        match answer {
            Some(true) => self.accept_fusion(tile),
            Some(false) => self.end_fusion(tile),
            None => {}
        }
    }

    /// For the tests and `--flow`.
    pub fn over_in(&mut self, tile: usize, change: impl FnOnce(&mut Over)) -> Result<(), String> {
        let content = self.tiles.get_mut(tile).and_then(Tile::content_mut);
        change(content.and_then(Content::over_mut).ok_or("no fusion")?);
        Ok(())
    }

    pub fn accept_fusion(&mut self, tile: usize) {
        let content = self.tiles.get_mut(tile).and_then(Tile::content_mut);
        if let Some(over) = content.and_then(Content::over_mut) {
            over.by_choice = true;
        }
    }

    // Drag and drop

    /// Shows the series, or asks what is wanted when it could be laid over the one there.
    pub(super) fn drop_series(
        &mut self,
        tile: usize,
        series: SeriesId,
        at: Option<Pos2>,
        services: Services,
    ) {
        self.active = tile;
        let base = self.tiles[tile].content();
        let several = base.is_some_and(|c| c.row.frame_count > 1);
        let possible = several && self.fusable(tile).iter().any(|s| s.id == series);
        match at.filter(|_| possible) {
            Some(at) => {
                self.dropped = Some(Dropped {
                    tile,
                    series,
                    at,
                    new: true,
                });
            }
            None => self.show_series(tile, series, services),
        }
    }

    pub(super) fn drop_menu(&mut self, ui: &Ui, services: Services) {
        let Some(dropped) = &mut self.dropped else {
            return;
        };
        let new = std::mem::take(&mut dropped.new);
        let (tile, series, at) = (dropped.tile, dropped.series, dropped.at);
        let top = self.series.iter().find(|s| s.id == series).map(name);
        let base = self.tiles.get(tile).and_then(Tile::content);
        let (Some(top), Some(base)) = (top, base.map(|c| (c.row.id, name(&c.row)))) else {
            self.dropped = None;
            return;
        };
        let grey = self.tiles[tile].content().and_then(Content::has_colours) == Some(false);
        let mut done = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let mut chosen = None;
        let area = egui::Area::new(ui.scope_id().with("dropped"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.colored_label(theme::DIM, format!("{top} on {}", base.1));
                    ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);
                    let mut entry = |ui: &mut Ui, text: &str, what: Drop| {
                        if ui.selectable_label(false, text).clicked() {
                            chosen = Some(what);
                        }
                    };
                    entry(ui, "Show it here", Drop::Show);
                    entry(ui, "Fusion: lay it over", Drop::Fuse);
                    entry(ui, "Fusion in MPR", Drop::Mpr);
                    if grey {
                        ui.separator();
                        for mode in Mode::ALL {
                            entry(ui, mode.name(), Drop::Join(mode));
                        }
                    }
                    ui.separator();
                    done |= ui.selectable_label(false, "Cancel").clicked();
                });
            });
        done |= !new && area.response.clicked_elsewhere();
        match chosen {
            Some(Drop::Show) => self.show_series(tile, series, services),
            Some(Drop::Fuse) => self.fuse(tile, series, services),
            Some(Drop::Join(mode)) => {
                self.active = tile;
                self.join_series(series, mode, services);
            }
            Some(Drop::Mpr) => {
                use crate::feature::{Command, Kind, Request};
                services.ask(Request::To(Kind::Mpr, Command::Fuse(base.0, series)));
            }
            None => {}
        }
        if done || chosen.is_some() {
            self.dropped = None;
        }
    }
}
