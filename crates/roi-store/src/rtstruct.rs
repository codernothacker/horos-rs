//! Contours of an RT Structure Set, and the images they lie on. They are read only: nothing
//! here writes such a file.
//!
//! # Where a contour goes
//! [`place`] puts it on the image that it names by its UID, when it lies in the plane of that
//! image. When it names none, or one that is not there, it goes onto the nearest image with
//! the same Frame of Reference, of the series that the file names or else of the one that most
//! contours fit. All of its points have to be within [`tolerance`] of that plane. Images of
//! another patient or another Frame of Reference never get any. What fits nowhere is counted
//! in [`Placed::left_out`], with the reason, and is on no image.
//!
//! # Holes
//! Several closed contours of one structure on one image are taken by the even-odd rule: one
//! inside another is a hole. That is what CLOSEDPLANAR_XOR says, and what CLOSED_PLANAR has
//! always been written for. A hole by a keyhole, one line that goes in and out again, needs
//! nothing of its own.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use dicom_core::Tag;
use dicom_dictionary_std::tags;
use viewer_roi::{Mask, Point, Shape, Spacing, with_holes};
use viewer_types::{PlaneGeometry, Vec3, dot};

use crate::data::{self, Obj, integer, integers, items, text, uid};
use crate::{ReadError, SourceImage};

pub const STRUCTURE_SET: &str = "1.2.840.10008.5.1.4.1.1.481.3";

/// Bigger files are not read.
pub const MAX_BYTES: u64 = 1 << 29;
/// Retired, so it is not in the dictionary.
const CONTOUR_OFFSET_VECTOR: Tag = Tag(0x3006, 0x0045);
const MAX_STRUCTURES: usize = 4096;
const MAX_CONTOURS: usize = 200_000;
/// Of all contours together.
const MAX_POINTS: usize = 20_000_000;

/// Of an image that does not say how thick it is, in mm.
const LEAST_TOLERANCE: f64 = 0.1;
const MOST_TOLERANCE: f64 = 1.0;
/// Two images that are closer than this are at the same place, in mm.
const SAME_PLACE: f64 = 0.01;

/// How far a point may be from the plane of its image, in mm: 0.4 times the thickness of the
/// slice, as in Horos, but never more than 1 mm. 0.1 mm if the thickness is not known.
pub fn tolerance(slice_thickness: Option<f64>) -> f64 {
    let thickness = slice_thickness.filter(|t| t.is_finite() && *t > 0.0);
    thickness.map_or(LEAST_TOLERANCE, |t| {
        (0.4 * t).clamp(LEAST_TOLERANCE, MOST_TOLERANCE)
    })
}

/// Who an image or a file is of, only to compare them.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Patient {
    id: Option<String>,
    name: Option<String>,
}

impl std::fmt::Debug for Patient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Patient")
    }
}

impl Patient {
    pub fn of_file(file: &viewer_dicom_core::DicomFile) -> Self {
        let plain = |t: &Option<String>| {
            let t = t.as_deref()?.replace('^', " ");
            let words: Vec<_> = t.split_whitespace().map(str::to_lowercase).collect();
            (!words.is_empty()).then(|| words.join(" "))
        };
        let meta = file.metadata();
        Self {
            id: plain(&meta.patient_id),
            name: plain(&meta.patient_name),
        }
    }

    /// By the ID, and by the name when one of them has no ID. Without either they are only
    /// the same if both have nothing.
    fn is(&self, other: &Self) -> bool {
        match (&self.id, &other.id) {
            (Some(a), Some(b)) => a == b,
            _ => self.name == other.name,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Closed,
    Open,
    Point,
}

#[derive(Clone, Debug, PartialEq)]
struct Contour {
    kind: Kind,
    /// In the patient, in mm.
    points: Vec<Vec3>,
    /// UIDs, and the frame from 1 if one is named.
    images: Vec<(String, Option<u32>)>,
}

/// One region of interest, such as an organ.
#[derive(Clone, Debug, PartialEq)]
pub struct Structure {
    pub name: String,
    /// As in the file, or `None`.
    pub color: Option<[u8; 3]>,
    frame_of_reference: Option<String>,
    contours: Vec<Contour>,
}

impl Structure {
    pub fn contours(&self) -> usize {
        self.contours.len()
    }
}

/// What a file says.
#[derive(Clone, Debug)]
pub struct StructureSet {
    /// Its name in the file. It may be long, but has one line.
    pub label: String,
    pub sop_instance_uid: String,
    pub patient: Patient,
    pub structures: Vec<Structure>,
    /// The series that it says it was drawn on.
    series: Vec<String>,
    /// Contours that could not be read.
    unread: BTreeMap<LeftOut, usize>,
}

/// Why a contour is on no image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LeftOut {
    OtherPatient,
    OtherFrameOfReference,
    /// Neither the image that it names is there, nor any in its plane.
    NoImage,
    /// It names an image, and lies beside it.
    OffPlane,
    NoPosition,
    /// It names no image, and several lie there.
    SeveralImages,
    /// Not planar, or of a type that is not in the standard.
    Unsupported,
    Damaged,
    TooMany,
}

impl std::fmt::Display for LeftOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OtherPatient => "of another patient than the images",
            Self::OtherFrameOfReference => "in another frame of reference than the images",
            Self::NoImage => "on no image that is here",
            Self::OffPlane => "outside the plane of the image named for them",
            Self::NoPosition => "for an image that does not say where it is in the patient",
            Self::SeveralImages => "without a named image, where several images lie",
            Self::Unsupported => "not planar, or of an unknown type",
            Self::Damaged => "damaged",
            Self::TooMany => "more than can be read",
        })
    }
}

/// Reads a file. An error or a contour that cannot be read never quotes the file.
pub fn read_structures(bytes: impl Into<Arc<[u8]>>) -> Result<StructureSet, ReadError> {
    let bytes: Arc<[u8]> = bytes.into();
    if bytes.len() as u64 > MAX_BYTES {
        return Err(ReadError::OtherObject);
    }
    let file = data::parse(&bytes).map_err(ReadError::Dicom)?;
    let obj = file.data_set();
    if text(obj, tags::SOP_CLASS_UID).as_deref() != Some(STRUCTURE_SET) {
        return Err(ReadError::OtherObject);
    }
    let mut set = StructureSet {
        label: text(obj, tags::STRUCTURE_SET_LABEL)
            .map(|t| data::short(&t, 64))
            .unwrap_or_default(),
        sop_instance_uid: uid(obj, tags::SOP_INSTANCE_UID).unwrap_or_default(),
        patient: Patient::of_file(&file),
        structures: Vec::new(),
        series: Vec::new(),
        unread: BTreeMap::new(),
    };
    let mut frames = Vec::new();
    for frame in items(obj, tags::REFERENCED_FRAME_OF_REFERENCE_SEQUENCE) {
        frames.extend(uid(frame, tags::FRAME_OF_REFERENCE_UID));
        let studies = items(frame, tags::RT_REFERENCED_STUDY_SEQUENCE).iter();
        let series = studies.flat_map(|s| items(s, tags::RT_REFERENCED_SERIES_SEQUENCE));
        let uids = series.filter_map(|s| uid(s, tags::SERIES_INSTANCE_UID));
        set.series.extend(uids);
    }
    frames.dedup();
    let only = <[String; 1]>::try_from(frames).ok().map(|[only]| only);
    let mut numbers: HashMap<u32, usize> = HashMap::new();
    for item in items(obj, tags::STRUCTURE_SET_ROI_SEQUENCE)
        .iter()
        .take(MAX_STRUCTURES)
    {
        let Some(number) = integer(item, tags::ROI_NUMBER) else {
            continue;
        };
        numbers.entry(number).or_insert(set.structures.len());
        let named = uid(item, tags::REFERENCED_FRAME_OF_REFERENCE_UID);
        set.structures.push(Structure {
            name: text(item, tags::ROI_NAME)
                .map(|t| data::short(&t, 64))
                .unwrap_or_default(),
            color: None,
            frame_of_reference: named.or_else(|| only.clone()),
            contours: Vec::new(),
        });
    }
    let (mut contours, mut points) = (0, 0);
    for item in items(obj, tags::ROI_CONTOUR_SEQUENCE) {
        let all = items(item, tags::CONTOUR_SEQUENCE);
        let at = integer(item, tags::REFERENCED_ROI_NUMBER).and_then(|n| numbers.get(&n));
        let Some(structure) = at.and_then(|at| set.structures.get_mut(*at)) else {
            // Nobody knows what they are.
            if !all.is_empty() {
                let known = set.structures.len() < MAX_STRUCTURES;
                let why = if known {
                    LeftOut::Damaged
                } else {
                    LeftOut::TooMany
                };
                *set.unread.entry(why).or_default() += all.len();
            }
            continue;
        };
        if let [r, g, b] = integers(item, tags::ROI_DISPLAY_COLOR)[..] {
            structure.color = Some([r, g, b].map(|v| v.min(255) as u8));
        }
        for item in all {
            let read = if contours >= MAX_CONTOURS || points >= MAX_POINTS {
                Err(LeftOut::TooMany)
            } else {
                contour(item)
            };
            match read {
                Ok(contour) => {
                    contours += 1;
                    points += contour.points.len();
                    structure.contours.push(contour);
                }
                Err(why) => *set.unread.entry(why).or_default() += 1,
            }
        }
    }
    Ok(set)
}

fn contour(item: &Obj) -> Result<Contour, LeftOut> {
    let kind = match text(item, tags::CONTOUR_GEOMETRIC_TYPE).as_deref() {
        Some("CLOSED_PLANAR" | "CLOSEDPLANAR_XOR" | "INTERPOLATED_PLANAR") => Kind::Closed,
        Some("OPEN_PLANAR") => Kind::Open,
        Some("POINT") => Kind::Point,
        _ => return Err(LeftOut::Unsupported),
    };
    // Retired: the contour would lie beside its points.
    let offset = numbers(item, CONTOUR_OFFSET_VECTOR).unwrap_or_default();
    if offset.iter().any(|v| *v != 0.0) {
        return Err(LeftOut::Unsupported);
    }
    let values = numbers(item, tags::CONTOUR_DATA).ok_or(LeftOut::Damaged)?;
    let (all, rest) = values.as_chunks::<3>();
    if !rest.is_empty() || values.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
        return Err(LeftOut::Damaged);
    }
    let mut points = all.to_vec();
    points.dedup();
    if kind == Kind::Closed && points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    let least = match kind {
        Kind::Closed => 3,
        Kind::Open => 2,
        Kind::Point => 1,
    };
    if points.len() < least || kind == Kind::Point && points.len() > 1 {
        return Err(LeftOut::Damaged);
    }
    let named = items(item, tags::CONTOUR_IMAGE_SEQUENCE).iter().take(16);
    let images = named.filter_map(|i| {
        let image = uid(i, tags::REFERENCED_SOP_INSTANCE_UID)?;
        Some((image, integer(i, tags::REFERENCED_FRAME_NUMBER)))
    });
    Ok(Contour {
        kind,
        points,
        images: images.collect(),
    })
}

/// `None` when it is not there, or something else than numbers.
fn numbers(item: &Obj, tag: Tag) -> Option<Vec<f64>> {
    item.get(tag)?.to_multi_float64().ok()
}

/// An image that contours can lie on.
#[derive(Clone, Debug)]
pub struct Slice {
    pub sop_instance_uid: String,
    pub series_instance_uid: String,
    pub frame_of_reference_uid: Option<String>,
    /// From 0.
    pub frame: u32,
    pub geometry: Option<PlaneGeometry>,
    pub slice_thickness: Option<f64>,
    pub patient: Patient,
}

impl Slice {
    pub fn of(source: &SourceImage, patient: Patient) -> Self {
        Self {
            sop_instance_uid: source.image.sop_instance_uid.clone(),
            series_instance_uid: source.series_instance_uid.clone(),
            frame_of_reference_uid: source.frame_of_reference_uid.clone(),
            frame: source.image.frame,
            geometry: source.geometry,
            slice_thickness: source.slice_thickness,
            patient,
        }
    }
}

/// All contours of one structure on one image, in pixels as ROIs have them: 0 is the centre of
/// the first one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contours {
    /// By the even-odd rule.
    pub closed: Vec<Vec<Point>>,
    pub open: Vec<Vec<Point>>,
    pub points: Vec<Point>,
}

impl Contours {
    /// Inside of the closed ones without the holes. `None` when there are none, or when they
    /// cross each other, so that there is no simple answer.
    pub fn area(&self, spacing: Spacing) -> Option<f64> {
        let [x, y] = spacing.pixel();
        let depths = self.depths()?;
        let mut sum = 0.0;
        for (ring, depth) in self.closed.iter().zip(depths) {
            let next = ring.iter().cycle().skip(1);
            // Seen from the first point, so that few digits are lost.
            let from = |p: &Point| [p.x - ring[0].x, p.y - ring[0].y];
            let pieces = ring.iter().zip(next).map(|(a, b)| {
                let ([ax, ay], [bx, by]) = (from(a), from(b));
                ax * by - ay * bx
            });
            let area = pieces.sum::<f64>().abs() / 2.0 * x * y;
            sum += if depth % 2 == 0 { area } else { -area };
        }
        Some(sum)
    }

    /// Of each closed one, how many others are around it. `None` when two cross.
    fn depths(&self) -> Option<Vec<usize>> {
        /// Pieces of outlines that are compared with each other.
        const MOST: usize = 20_000_000;
        if self.closed.is_empty() {
            return None;
        }
        let boxes: Vec<[f64; 4]> = self.closed.iter().map(|r| bounds(r)).collect();
        let mut depths = vec![0; self.closed.len()];
        let mut work = 0;
        for (i, ring) in self.closed.iter().enumerate() {
            for (j, other) in self.closed.iter().enumerate() {
                let ([l, t, r, b], [ol, ot, or, ob]) = (boxes[i], boxes[j]);
                if i == j || l > or || ol > r || t > ob || ot > b {
                    continue;
                }
                work += ring.len().saturating_mul(other.len());
                if work > MOST {
                    return None;
                }
                depths[i] += usize::from(lies_in(ring, other)?);
            }
        }
        Some(depths)
    }

    /// Whether each closed one is a hole. All are outlines when they cross each other.
    pub fn holes(&self) -> Vec<bool> {
        let depths = self.depths().unwrap_or(vec![0; self.closed.len()]);
        depths.iter().map(|d| d % 2 == 1).collect()
    }

    /// The closed ones as polygons that need no holes: a line goes from the outline to each hole
    /// and back. Those that cross each other stay as they are.
    pub fn outlines(&self) -> Vec<Vec<Point>> {
        let Some(depths) = self.depths() else {
            return self.closed.clone();
        };
        let mut holes: Vec<Vec<Vec<Point>>> = vec![Vec::new(); depths.len()];
        let mut alone = Vec::new();
        for (i, ring) in self
            .closed
            .iter()
            .enumerate()
            .filter(|(i, _)| depths[*i] % 2 == 1)
        {
            let mut others = self.closed.iter().enumerate();
            let around = others
                .position(|(j, o)| depths[j] + 1 == depths[i] && lies_in(ring, o) == Some(true));
            match around {
                Some(j) => holes[j].push(ring.clone()),
                None => alone.push(ring.clone()),
            }
        }
        let outer = self.closed.iter().zip(holes).zip(&depths);
        let outer = outer.filter(|(_, depth)| *depth % 2 == 0);
        let whole = outer.map(|((ring, holes), _)| with_holes(ring.clone(), holes));
        whole.chain(alone).collect()
    }

    /// The pixels inside, without those of holes. `None` when there are none.
    pub fn mask(&self, width: u32, height: u32) -> Option<Mask> {
        let mut out: Option<Mask> = None;
        for ring in &self.closed {
            let shape = Shape::ClosedPolygon(ring.clone());
            let Some(mask) = Mask::from_shape(&shape, width, height) else {
                continue;
            };
            out = Some(match out {
                Some(before) => either(&before, &mask)?,
                None => mask,
            });
        }
        out.map(|m| m.cropped()).filter(|m| m.count() > 0)
    }
}

/// The pixels that only one of them has.
fn either(a: &Mask, b: &Mask) -> Option<Mask> {
    let (ax, ay, aw, ah) = a.bounds();
    let (bx, by, bw, bh) = b.bounds();
    let (x, y) = (ax.min(bx), ay.min(by));
    let right = (ax + aw as i32).max(bx + bw as i32);
    let bottom = (ay + ah as i32).max(by + bh as i32);
    let (w, h) = ((right - x) as usize, (bottom - y) as usize);
    let mut data = vec![0u8; w * h];
    for m in [a, b] {
        let (mx, my, mw, _) = m.bounds();
        for (row, line) in m.data().chunks(mw.max(1) as usize).enumerate() {
            let from = ((my - y) as usize + row) * w + (mx - x) as usize;
            for (to, from) in data[from..].iter_mut().zip(line) {
                *to ^= u8::from(*from != 0);
            }
        }
    }
    Mask::new(x, y, w as u32, h as u32, data)
}

/// Left, top, right and bottom.
fn bounds(ring: &[Point]) -> [f64; 4] {
    let start = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    ring.iter().fold(start, |[l, t, r, b], p| {
        [l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)]
    })
}

/// Whether the first is inside of the second. They may touch. `None` when they cross.
fn lies_in(ring: &[Point], other: &[Point]) -> Option<bool> {
    /// In pixels.
    const TOUCH: f64 = 1e-6;
    let mut found = None;
    let sides = |a: Point, b: Point, p: Point| {
        ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)) / (b.x - a.x).hypot(b.y - a.y)
    };
    let pieces = |r: &[Point]| -> Vec<[Point; 2]> {
        let next = r.iter().cycle().skip(1);
        r.iter().zip(next).map(|(a, b)| [*a, *b]).collect()
    };
    let around = pieces(other);
    // `None` on the outline itself.
    let is_in = |p: Point| {
        let mut inside = false;
        for [c, d] in &around {
            let along = [d.x - c.x, d.y - c.y];
            let from = [p.x - c.x, p.y - c.y];
            let long = along[0] * along[0] + along[1] * along[1];
            let part = ((from[0] * along[0] + from[1] * along[1]) / long).clamp(0.0, 1.0);
            let off = (from[0] - part * along[0]).hypot(from[1] - part * along[1]);
            if off <= TOUCH {
                return None;
            }
            if (c.y > p.y) != (d.y > p.y) && p.x < along[0] * from[1] / along[1] + c.x {
                inside = !inside;
            }
        }
        Some(inside)
    };
    for [a, b] in pieces(ring) {
        let across = |p: f64, q: f64| p.min(q) < -TOUCH && p.max(q) > TOUCH;
        let crosses = around.iter().any(|[c, d]| {
            across(sides(*c, *d, a), sides(*c, *d, b)) && across(sides(a, b, *c), sides(a, b, *d))
        });
        if crosses {
            return None;
        }
        // All corners may lie on the other one.
        let middle = Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
        for inside in [a, middle].into_iter().filter_map(is_in) {
            if *found.get_or_insert(inside) != inside {
                return None;
            }
        }
    }
    // The same outline twice encloses nothing.
    found
}

/// A structure on an image.
#[derive(Clone, Debug, PartialEq)]
pub struct OnSlice {
    /// In the images that were given.
    pub slice: usize,
    /// In [`StructureSet::structures`].
    pub structure: usize,
    pub contours: Contours,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    /// By image and structure.
    pub on: Vec<OnSlice>,
    /// Contours that are on an image.
    pub placed: usize,
    /// Those of them that name an image that is not there, and are on another one in the same
    /// plane.
    pub on_another: usize,
    pub left_out: BTreeMap<LeftOut, usize>,
}

/// Images of one series and direction, by their place along it.
struct Stack {
    series: usize,
    normal: Vec3,
    /// In mm.
    at: Vec<(f64, usize)>,
}

struct Places<'a> {
    slices: &'a [Slice],
    by_uid: HashMap<&'a str, Vec<usize>>,
    /// By Frame of Reference.
    stacks: HashMap<&'a str, Vec<Stack>>,
}

enum Fit {
    On(usize),
    /// It fits these, each of another series, and the file has to tell which.
    OneOf(Vec<(usize, usize)>),
}

impl<'a> Places<'a> {
    fn new(slices: &'a [Slice], patient: &Patient) -> Self {
        let mut by_uid: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut stacks: HashMap<&str, Vec<Stack>> = HashMap::new();
        let mut series: HashMap<&str, usize> = HashMap::new();
        for (i, slice) in slices.iter().enumerate() {
            by_uid.entry(&slice.sop_instance_uid).or_default().push(i);
            let (Some(frame), Some(plane)) = (&slice.frame_of_reference_uid, &slice.geometry)
            else {
                continue;
            };
            if !slice.patient.is(patient) {
                continue;
            }
            let next = series.len();
            let number = *series.entry(&slice.series_instance_uid).or_insert(next);
            let normal = plane.normal();
            let stacks = stacks.entry(frame).or_default();
            let place = (dot(plane.origin, normal), i);
            let same = |s: &&mut Stack| s.series == number && dot(s.normal, normal) > 1.0 - 1e-9;
            // The newest first: that is the one, except for a series that jumps.
            match stacks.iter_mut().rev().take(64).find(same) {
                Some(stack) => stack.at.push(place),
                None => stacks.push(Stack {
                    series: number,
                    normal,
                    at: vec![place],
                }),
            }
        }
        for stack in stacks.values_mut().flatten() {
            stack
                .at
                .sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        }
        Self {
            slices,
            by_uid,
            stacks,
        }
    }

    /// How far the furthest point is from the plane, when that is near enough.
    fn off(&self, slice: usize, points: &[Vec3]) -> Option<f64> {
        let slice = &self.slices[slice];
        let plane = slice.geometry.as_ref()?;
        let normal = plane.normal();
        let at = dot(plane.origin, normal);
        let most = points.iter().map(|p| (dot(*p, normal) - at).abs());
        let most = most.fold(0.0, f64::max);
        // The digits of the file count: 0.4 times 2.5 is a millimetre.
        (most <= tolerance(slice.slice_thickness) + 1e-6).then_some(most)
    }

    fn named(&self, set: &StructureSet, frame: Option<&str>, contour: &Contour) -> Named {
        let mut why = None;
        let mut best: Option<(f64, usize)> = None;
        for (image, wanted) in &contour.images {
            for i in self.by_uid.get(image.as_str()).into_iter().flatten() {
                let slice = &self.slices[*i];
                if wanted.is_some_and(|w| w != slice.frame + 1) {
                    continue;
                }
                let other = frame.zip(slice.frame_of_reference_uid.as_deref());
                if !slice.patient.is(&set.patient) {
                    why = why.or(Some(LeftOut::OtherPatient));
                } else if other.is_some_and(|(a, b)| a != b) {
                    why = why.or(Some(LeftOut::OtherFrameOfReference));
                } else if slice.geometry.is_none() {
                    why = why.or(Some(LeftOut::NoPosition));
                } else if let Some(off) = self.off(*i, &contour.points) {
                    if best.is_none_or(|b| off < b.0) {
                        best = Some((off, *i));
                    }
                } else {
                    why = why.or(Some(LeftOut::OffPlane));
                }
            }
        }
        match (best, why) {
            (Some((_, i)), _) => Named::On(i),
            (None, Some(why)) => Named::Not(why),
            (None, None) => Named::Missing,
        }
    }

    /// The nearest image of each series, if it is near enough.
    fn in_plane(&self, frame: Option<&str>, contour: &Contour) -> Result<Fit, LeftOut> {
        let stacks = frame.and_then(|f| self.stacks.get(f));
        let Some(stacks) = stacks else {
            let any = frame.is_some() && !self.stacks.is_empty();
            return Err(if any {
                LeftOut::OtherFrameOfReference
            } else {
                LeftOut::NoImage
            });
        };
        let first = contour.points.first().ok_or(LeftOut::Damaged)?;
        let mut found: Vec<(usize, usize)> = Vec::new();
        let mut several = false;
        for stack in stacks {
            let at = dot(*first, stack.normal);
            let next = stack.at.partition_point(|s| s.0 < at);
            let near = [next.checked_sub(1), Some(next)];
            let near = near.into_iter().flatten().filter_map(|i| stack.at.get(i));
            let near = near.min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()));
            let Some((place, slice)) = near else {
                continue;
            };
            if self.off(*slice, &contour.points).is_none() {
                continue;
            }
            let from = stack.at.partition_point(|s| s.0 < place - SAME_PLACE);
            let to = stack.at.partition_point(|s| s.0 <= place + SAME_PLACE);
            if to - from > 1 {
                several = true;
            } else {
                found.push((stack.series, *slice));
            }
        }
        match (found.is_empty(), several) {
            (true, true) => Err(LeftOut::SeveralImages),
            (true, false) => Err(LeftOut::NoImage),
            _ => Ok(Fit::OneOf(found)),
        }
    }
}

enum Named {
    On(usize),
    /// The image is there, and is not the right one.
    Not(LeftOut),
    Missing,
}

/// Finds the images of all contours. See the top of this file.
pub fn place(set: &StructureSet, slices: &[Slice]) -> Placed {
    let mut out = Placed {
        left_out: set.unread.clone(),
        ..Placed::default()
    };
    let mut leave = |why, n: usize| *out.left_out.entry(why).or_default() += n;
    let all = || set.structures.iter().enumerate();
    if !slices.is_empty() && !slices.iter().any(|s| s.patient.is(&set.patient)) {
        let n: usize = all().map(|s| s.1.contours.len()).sum();
        if n > 0 {
            leave(LeftOut::OtherPatient, n);
        }
        return out;
    }
    let places = Places::new(slices, &set.patient);
    let mut fits: Vec<(usize, &Contour, Fit)> = Vec::new();
    // How many contours fit each series, for those that name no image.
    let mut votes: BTreeMap<usize, (bool, usize)> = BTreeMap::new();
    for (i, structure) in all() {
        let frame = structure.frame_of_reference.as_deref();
        for contour in &structure.contours {
            let fit = match places.named(set, frame, contour) {
                Named::On(slice) => Ok(Fit::On(slice)),
                Named::Not(why) => Err(why),
                Named::Missing => places.in_plane(frame, contour),
            };
            match fit {
                Ok(fit) => {
                    if let Fit::OneOf(found) = &fit {
                        for (series, slice) in found {
                            let uid = &slices[*slice].series_instance_uid;
                            let vote = votes
                                .entry(*series)
                                .or_insert((set.series.contains(uid), 0));
                            vote.1 += 1;
                        }
                    }
                    fits.push((i, contour, fit));
                }
                Err(why) => leave(why, 1),
            }
        }
    }
    // One that the file names, then the one that most fit, then the first.
    let order = |v: &(&usize, &(bool, usize))| (*v.1, std::cmp::Reverse(*v.0));
    let chosen = votes.iter().max_by_key(order).map(|v| *v.0);
    let mut on: BTreeMap<(usize, usize), Contours> = BTreeMap::new();
    for (structure, contour, fit) in fits {
        let slice = match fit {
            Fit::On(slice) => slice,
            Fit::OneOf(found) => match found.iter().find(|f| Some(f.0) == chosen) {
                Some((_, slice)) => {
                    out.on_another += usize::from(!contour.images.is_empty());
                    *slice
                }
                None => {
                    leave(LeftOut::NoImage, 1);
                    continue;
                }
            },
        };
        let Some(plane) = slices[slice].geometry.as_ref() else {
            continue;
        };
        let points = contour.points.iter().map(|p| {
            let (x, y, _) = plane.patient_to_pixel(*p);
            Point::new(x, y)
        });
        out.placed += 1;
        let contours = on.entry((slice, structure)).or_default();
        match contour.kind {
            Kind::Closed => contours.closed.push(points.collect()),
            Kind::Open => contours.open.push(points.collect()),
            Kind::Point => contours.points.extend(points),
        }
    }
    let on = on
        .into_iter()
        .map(|((slice, structure), contours)| OnSlice {
            slice,
            structure,
            contours,
        });
    out.on = on.collect();
    out
}
