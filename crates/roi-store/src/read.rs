use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use dicom_dictionary_std::tags;
use viewer_dicom_core::{DicomError, DicomFile};
use viewer_roi::{Mask, Point, Roi, Shape, horos::ConvertError, horos::ImportError};

use crate::codes::{self, Code};
use crate::color::from_cielab;
use crate::data::{
    self, MAX_ROIS, Obj, SEGMENTATION, clean, code, integer, integers, items, number, text, uid,
};
use crate::earlier::Lines;
use crate::geometry::{self, Found, Graphic, GraphicType, are_arms, cobb, digest, mask_digest};
use crate::private::{self, Content, Entry, Later, MAX_MASK_PIXELS};
use crate::{ImageRef, Measurement, Version, horos};

const SR_CLASSES: &str = "1.2.840.10008.5.1.4.1.1.88.";
const IMPLICIT: &str = "1.2.840.10008.1.2";
/// Uncompressed: Implicit, Explicit, deflated and Big Endian.
const NATIVE: [&str; 4] = [
    IMPLICIT,
    "1.2.840.10008.1.2.1",
    "1.2.840.10008.1.2.1.99",
    "1.2.840.10008.1.2.2",
];
/// Bytes of texts and values that several ROIs get from one place in a file, and of
/// ellipses that become polygons.
const MAX_COPIED: usize = 1 << 28;
/// Segmentations of one report, which stay in memory while it is read.
const MAX_FILES: usize = 4096;
const MAX_FILE_BYTES: usize = 1 << 31;

/// Why nothing was read. The texts do not quote the file.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadError {
    /// The cause can quote values of the file: do not log it.
    #[error("the DICOM file could not be read")]
    Dicom(#[source] DicomError),
    #[error("the file holds no ROIs, but another kind of DICOM object")]
    OtherObject,
    #[error("the ROI file does not name its image")]
    NoImage,
    #[error("the Horos ROI file has no archive")]
    NoArchive,
    #[error("the Horos archive could not be read: {0}")]
    Archive(ImportError),
    #[error("this kind of segmentation is not supported")]
    SegmentationType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A measurement report, of this or another program: see [`Version::written_here`].
    Report,
    /// A segmentation by itself, without the report that measures it.
    Segmentation,
    /// Horos or OsiriX.
    Horos,
}

/// How much of the ROI is as it was drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fidelity {
    /// Written by this program and unchanged.
    Exact,
    /// Another program changed the coordinates, and those were taken. The other
    /// properties are the old ones.
    Changed,
    /// Written by a newer version of this program. Only what every program can read:
    /// the outline is straight between its points, colour and the like are defaults.
    /// Saving would lose what the newer version knows.
    NewerFormat,
    /// Of another program, or its private element was removed. Same limits.
    PublicOnly,
    /// The segmentation is missing. The pixels come from the private element, so nobody
    /// knows whether they were changed there.
    SegmentationMissing,
    /// From an archive of Horos or OsiriX.
    Imported,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedRoi {
    pub roi: Roi,
    /// Tracking UID, to give back to [`crate::save`]. `None` if the file has none, or for
    /// the second and later ROIs that share one.
    pub uid: Option<String>,
    /// Values as written, which can be of another program.
    pub measurements: Vec<Measurement>,
    pub fidelity: Fidelity,
    /// Another program changed the name, comment or text, and the new one was taken.
    pub text_changed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedImage {
    pub image: ImageRef,
    pub rois: Vec<LoadedRoi>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoiError {
    #[error("{0}")]
    Archive(ImportError),
    #[error("{0}")]
    Convert(ConvertError),
}

/// Something in the file that is not among the ROIs, or not as it should be. Tell the
/// user before the set is saved again.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Problem {
    #[error("the private element is damaged; the ROIs are as other programs see them")]
    PrivateDamaged,
    #[error("a segmentation that belongs to the ROIs is missing or cannot be read")]
    SegmentationMissing { sop_instance_uid: String },
    #[error("a brush ROI could not be found in its segmentation")]
    SegmentMissing { group: usize },
    #[error("measurement group {group} has a kind of region that is not supported")]
    Unsupported { group: usize },
    #[error("measurement group {group} does not say which image it belongs to")]
    NoImage { group: usize },
    #[error("measurement group {group} belongs to several frames; it is shown on the first")]
    SeveralFrames { group: usize },
    /// The rest was not read.
    #[error("the ROIs exceed the size limit")]
    TooLarge,
    /// None of its pixels is set, so that it has no ROIs.
    #[error("the segmentation is empty: none of its pixels is set")]
    EmptySegmentation,
    #[error("ROI {index} was left out: {error}")]
    Roi { index: usize, error: RoiError },
    #[error("ROI {index} was shown on all images of its series in Horos")]
    OnWholeSeries { index: usize },
}

/// The contents of one file.
#[derive(Clone, Debug)]
pub struct Report {
    pub origin: Origin,
    pub version: Version,
    pub images: Vec<LoadedImage>,
    pub problems: Vec<Problem>,
    /// Whether the program that wrote it knows the kinds that came later.
    pub(crate) later: bool,
    /// Those that it has, as programs that do not know them see them.
    pub(crate) lines: Vec<Lines>,
    index: HashMap<ImageRef, usize>,
    /// What may still be added.
    rois_left: usize,
    copies_left: usize,
    /// One of them did not suffice.
    full: bool,
}

impl Report {
    fn new(origin: Origin, version: Version) -> Self {
        Self {
            origin,
            version,
            images: Vec::new(),
            problems: Vec::new(),
            later: false,
            lines: Vec::new(),
            index: HashMap::new(),
            rois_left: MAX_ROIS,
            copies_left: MAX_COPIED,
            full: false,
        }
    }

    /// Counts ROIs and copied bytes. False when there are too many, which is then told.
    fn spend(&mut self, rois: usize, copied: usize) -> bool {
        let left = (
            self.rois_left.checked_sub(rois),
            self.copies_left.checked_sub(copied),
        );
        if let (false, (Some(rois), Some(copied))) = (self.full, left) {
            (self.rois_left, self.copies_left) = (rois, copied);
            return true;
        }
        if !self.full {
            self.full = true;
            self.problems.push(Problem::TooLarge);
        }
        false
    }

    pub(crate) fn add(&mut self, image: ImageRef, roi: LoadedRoi) {
        if !self.spend(1, 0) {
            return;
        }
        let next = self.images.len();
        let i = *self.index.entry(image.clone()).or_insert(next);
        if i == next {
            let rois = Vec::new();
            self.images.push(LoadedImage { image, rois });
        }
        self.images[i].rois.push(roi);
    }
}

/// Whether [`read`] is worth trying: a structured report or a segmentation. For a quick
/// look at a library.
pub fn is_roi_file(sop_class_uid: &str) -> bool {
    sop_class_uid == SEGMENTATION || sop_class_uid.starts_with(SR_CLASSES)
}

/// Reads one file. `segmentation` is asked for the files of a report's brush ROIs, by SOP
/// Instance UID; without them see [`Fidelity::SegmentationMissing`].
///
/// A structured report without any ROI is not an error: its list is empty.
pub fn read(
    bytes: Vec<u8>,
    segmentation: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Report, ReadError> {
    let bytes: Arc<[u8]> = bytes.into();
    let file = data::parse(&bytes).map_err(ReadError::Dicom)?;
    let obj = file.data_set();
    let class = file.metadata().sop_class_uid.as_deref().unwrap_or_default();
    let origin = if class == SEGMENTATION {
        Origin::Segmentation
    } else if !class.starts_with(SR_CLASSES) {
        return Err(ReadError::OtherObject);
    } else if horos::is_horos(obj) {
        Origin::Horos
    } else {
        Origin::Report
    };
    let mut report = Report::new(origin, version(&file));
    match origin {
        Origin::Segmentation => {
            Masks::open(file)?.all(&mut report);
        }
        Origin::Horos => {
            let implicit = file.metadata().transfer_syntax_uid == IMPLICIT;
            horos::read(obj, &bytes, implicit, &mut report)?;
        }
        Origin::Report => {
            let content = private::read(obj);
            report.version.written_here = !matches!(content, Content::Absent);
            let entries = match content {
                Content::Block(block, later) => {
                    report.later = later != Later::Unknown;
                    if later == Later::Damaged {
                        report.problems.push(Problem::PrivateDamaged);
                    }
                    let entries = block.rois.into_iter().map(|e| (e.uid.clone(), e));
                    Private::Known(entries.collect(), later == Later::Newer)
                }
                Content::Newer => Private::Newer,
                Content::Absent => Private::None,
                Content::Damaged => {
                    report.problems.push(Problem::PrivateDamaged);
                    Private::None
                }
            };
            let mut tree = Tree {
                root: obj,
                report: &mut report,
                private: entries,
                files: HashMap::new(),
                file_bytes: 0,
                fetch: segmentation,
                budget: MAX_MASK_PIXELS,
                groups: 0,
            };
            tree.walk(obj);
        }
    }
    Ok(report)
}

fn version(file: &DicomFile) -> Version {
    let (meta, obj) = (file.metadata(), file.data_set());
    let own = |uid: &Option<String>| uid.clone().unwrap_or_default();
    let digits = |tag, n| {
        let text = text(obj, tag).unwrap_or_default();
        let digits = text.chars().filter(char::is_ascii_digit).take(n);
        format!("{:0<n$}", digits.collect::<String>())
    };
    let series = |tag| {
        items(obj, tag)
            .iter()
            .flat_map(|study| items(study, tags::REFERENCED_SERIES_SEQUENCE))
    };
    let instances = |series| items(series, tags::REFERENCED_SOP_SEQUENCE).iter();
    let is_mask =
        |i: &Obj| text(i, tags::REFERENCED_SOP_CLASS_UID).as_deref() == Some(SEGMENTATION);
    Version {
        sop_class_uid: own(&meta.sop_class_uid),
        sop_instance_uid: own(&meta.sop_instance_uid),
        series_instance_uid: own(&meta.series_instance_uid),
        study_instance_uid: own(&meta.study_instance_uid),
        instance_number: integer(obj, tags::INSTANCE_NUMBER),
        created: digits(tags::CONTENT_DATE, 8) + &digits(tags::CONTENT_TIME, 6),
        predecessors: series(tags::PREDECESSOR_DOCUMENTS_SEQUENCE)
            .flat_map(instances)
            .filter_map(|i| text(i, tags::REFERENCED_SOP_INSTANCE_UID))
            .collect(),
        segmentation_series_uid: series(tags::CURRENT_REQUESTED_PROCEDURE_EVIDENCE_SEQUENCE)
            .find(|s| instances(s).any(is_mask))
            .and_then(|s| text(s, tags::SERIES_INSTANCE_UID)),
        written_here: false,
    }
}

/// The image of a reference, its frame counted from 0, and whether it names more frames.
/// `None` without a UID or with a frame that cannot exist.
fn image_ref(reference: &Obj) -> Option<(ImageRef, bool)> {
    let frames = integers(reference, tags::REFERENCED_FRAME_NUMBER);
    let image = ImageRef {
        sop_class_uid: uid(reference, tags::REFERENCED_SOP_CLASS_UID).unwrap_or_default(),
        sop_instance_uid: uid(reference, tags::REFERENCED_SOP_INSTANCE_UID)?,
        frame: frames.first().unwrap_or(&1).checked_sub(1)?,
    };
    Some((image, frames.len() > 1))
}

fn name_of(item: &Obj) -> Option<Code> {
    code(item, tags::CONCEPT_NAME_CODE_SEQUENCE)
}

fn is_type(item: &Obj, value_type: &str) -> bool {
    text(item, tags::VALUE_TYPE).as_deref() == Some(value_type)
}

fn is_group(item: &Obj) -> bool {
    is_type(item, "CONTAINER") && name_of(item).is_some_and(|n| n.is(&codes::GROUP))
}

enum Private {
    None,
    Newer,
    /// Whether there are more that this program does not know.
    Known(HashMap<String, Entry>, bool),
}

/// What a measurement group says, as every program can read it.
#[derive(Default)]
struct Group {
    label: Option<String>,
    uid: Option<String>,
    finding: Option<String>,
    comment: Option<String>,
    measurements: Vec<Measurement>,
    graphics: Vec<(Found, Option<ImageRef>)>,
    seen: HashSet<(String, Option<ImageRef>)>,
    segments: Vec<Obj>,
    segment_sources: Vec<ImageRef>,
    several_frames: bool,
    unsupported: bool,
}

struct Tree<'a> {
    root: &'a Obj,
    report: &'a mut Report,
    private: Private,
    /// Segmentations that were asked for.
    files: HashMap<String, Option<Masks>>,
    file_bytes: usize,
    fetch: &'a mut dyn FnMut(&str) -> Option<Vec<u8>>,
    budget: usize,
    groups: usize,
}

impl Tree<'_> {
    /// `DicomFile` limits the depth of sequences.
    fn walk(&mut self, item: &Obj) {
        if self.report.full {
            return;
        }
        let children = items(item, tags::CONTENT_SEQUENCE);
        // Some programs put coordinates below a value without a group around it.
        if is_group(item) || children.iter().any(|c| is_type(c, "SCOORD")) {
            let group = self.group(item);
            self.take(group);
            self.groups += 1;
        } else {
            for child in children {
                self.walk(child);
            }
        }
    }

    fn group(&self, item: &Obj) -> Group {
        let mut group = Group::default();
        if is_type(item, "NUM") {
            group.measurements.extend(measurement(item));
        }
        let parent = name_of(item).filter(|_| is_type(item, "NUM")).map(Rc::new);
        self.collect(item, parent.as_ref(), true, &mut group);
        group
    }

    fn collect(&self, item: &Obj, value: Option<&Rc<Code>>, top: bool, group: &mut Group) {
        for child in items(item, tags::CONTENT_SEQUENCE) {
            let name = name_of(child).map(Rc::new);
            let named = |code: &Code| name.as_ref().is_some_and(|n| n.is(code));
            let value_type = text(child, tags::VALUE_TYPE).unwrap_or_default();
            match value_type.as_str() {
                "TEXT" if top => {
                    let value = text(child, tags::TEXT_VALUE);
                    if named(&codes::TRACKING_ID) {
                        group.label = value;
                    } else if named(&codes::COMMENT) {
                        group.comment = value;
                    } else if named(&codes::FINDING) {
                        group.finding = value;
                    }
                }
                "UIDREF" if top && named(&codes::TRACKING_UID) => {
                    group.uid = text(child, tags::UID).filter(|uid| data::is_uid(uid));
                }
                "NUM" => {
                    if top {
                        group.measurements.extend(measurement(child));
                    }
                    self.collect(child, name.as_ref(), false, group);
                }
                "SCOORD" => self.coordinates(child, name, value, group),
                "SCOORD3D" => group.unsupported = true,
                "IMAGE" => {
                    let reference = items(child, tags::REFERENCED_SOP_SEQUENCE).first();
                    let Some(reference) = reference else {
                        continue;
                    };
                    let class = text(reference, tags::REFERENCED_SOP_CLASS_UID);
                    if named(&codes::REFERENCED_SEG_FRAME) || named(&codes::REFERENCED_SEGMENT) {
                        if class.as_deref() == Some(SEGMENTATION) {
                            group.segments.push(reference.clone());
                        }
                    } else if named(&codes::SOURCE_FOR_SEGMENTATION) {
                        let source = image_ref(reference);
                        group.segment_sources.extend(source.map(|(image, _)| image));
                    }
                }
                _ => {}
            }
        }
    }

    fn coordinates(
        &self,
        item: &Obj,
        name: Option<Rc<Code>>,
        value: Option<&Rc<Code>>,
        group: &mut Group,
    ) {
        let kind = text(item, tags::GRAPHIC_TYPE);
        let kind = kind.as_deref().and_then(GraphicType::parse);
        let points = item
            .get(tags::GRAPHIC_DATA)
            .and_then(|e| e.to_multi_float32().ok())
            .unwrap_or_default();
        let (pairs, rest) = points.as_chunks::<2>();
        let origin = text(item, tags::PIXEL_ORIGIN_INTERPRETATION);
        let (Some(kind), [], false) = (kind, rest, origin.as_deref() == Some("VOLUME")) else {
            group.unsupported = true;
            return;
        };
        let source = items(item, tags::CONTENT_SEQUENCE)
            .iter()
            .filter_map(|c| self.target(c))
            .find(|c| is_type(c, "IMAGE"))
            .and_then(|c| items(c, tags::REFERENCED_SOP_SEQUENCE).first())
            .and_then(image_ref);
        group.several_frames |= source.as_ref().is_some_and(|(_, several)| *several);
        let graphic = Graphic {
            kind,
            points: pairs.to_vec(),
            purpose: name.map_or(codes::SOURCE_OF_MEASUREMENT, Rc::unwrap_or_clone),
        };
        let image = source.map(|(image, _)| image);
        // Some programs repeat the coordinates below each value.
        if group.seen.insert((digest([&graphic]), image.clone())) {
            let measurement = value.cloned();
            let found = Found {
                graphic,
                measurement,
            };
            group.graphics.push((found, image));
        }
    }

    /// The item itself, or the one it refers to by its place in the tree.
    fn target<'b>(&'b self, item: &'b Obj) -> Option<&'b Obj> {
        let path = integers(item, tags::REFERENCED_CONTENT_ITEM_IDENTIFIER);
        let [_, path @ ..] = path.as_slice() else {
            return Some(item);
        };
        path.iter().try_fold(self.root, |item, &i| {
            items(item, tags::CONTENT_SEQUENCE).get((i as usize).checked_sub(1)?)
        })
    }

    fn take(&mut self, mut group: Group) {
        let n = self.groups;
        if group.unsupported {
            self.report.problems.push(Problem::Unsupported { group: n });
        }
        if group.several_frames {
            let problem = Problem::SeveralFrames { group: n };
            self.report.problems.push(problem);
        }
        let entry = match (&mut self.private, &group.uid) {
            (Private::Known(entries, _), Some(uid)) => entries.remove(uid),
            _ => None,
        };
        let segments = std::mem::take(&mut group.segments);
        if !segments.is_empty() {
            self.brushes(group, entry, &segments);
        } else if !group.graphics.is_empty() {
            self.vectors(group, entry);
        }
    }

    fn vectors(&mut self, mut group: Group, entry: Option<Entry>) {
        let n = self.groups;
        let graphics = std::mem::take(&mut group.graphics);
        let hash = digest(graphics.iter().map(|(f, _)| &f.graphic));
        if let Some(entry) = entry {
            let unchanged = entry.coordinates == hash;
            let label = entry.label.clone();
            match (unchanged, entry.restore(&mut self.budget)) {
                (true, Some(roi)) => {
                    let is_later =
                        matches!(roi.shape, Shape::Axis(_) | Shape::Perpendicular { .. });
                    let seen = is_later.then(|| graphics.clone());
                    let Some(image) = graphics.into_iter().find_map(|(_, i)| i) else {
                        self.report.problems.push(Problem::NoImage { group: n });
                        return;
                    };
                    if let (Some(uid), Some(seen)) = (&group.uid, seen) {
                        let seen = self.as_lines(&group, seen);
                        let (uid, image) = (uid.clone(), image.clone());
                        self.report.lines.push(Lines { uid, image, seen });
                    }
                    self.add(group, image, roi, Some(&label), Fidelity::Exact);
                    return;
                }
                (_, None) => self.report.problems.push(Problem::PrivateDamaged),
                (false, Some(style)) => {
                    self.public(group, graphics, Some((style, label)));
                    return;
                }
            }
        }
        self.public(group, graphics, None);
    }

    /// What a program makes of a group that does not know its kind.
    fn as_lines(&mut self, group: &Group, graphics: Vec<(Found, Option<ImageRef>)>) -> Vec<Roi> {
        let empty = Report::new(Origin::Report, self.report.version.clone());
        let mut report = std::mem::replace(self.report, empty);
        let group = Group {
            label: group.label.clone(),
            finding: group.finding.clone(),
            comment: group.comment.clone(),
            ..Group::default()
        };
        self.public(group, graphics, None);
        std::mem::swap(self.report, &mut report);
        let rois = report.images.into_iter().flat_map(|i| i.rois);
        rois.map(|r| r.roi).collect()
    }

    /// ROIs from coordinates that this program did not write as they are.
    fn public(
        &mut self,
        mut group: Group,
        graphics: Vec<(Found, Option<ImageRef>)>,
        mut style: Option<(Roi, String)>,
    ) {
        let n = self.groups;
        let mut shapes = Vec::new();
        let mut rest = graphics.as_slice();
        while let [(first, image), more @ ..] = rest {
            rest = more;
            let mut found = Vec::new();
            if let [(second, other), after @ ..] = more
                && image == other
                && are_arms(first, second)
            {
                rest = after;
                found.extend(cobb(&first.graphic, &second.graphic));
            } else {
                // Coordinates are as long as the file says, except these.
                let (points, copied) = match (first.graphic.kind, first.graphic.points.len()) {
                    (GraphicType::Multipoint, n) => (n, 0),
                    (GraphicType::Ellipse, _) => (1, geometry::MAX_RING * size_of::<Point>()),
                    _ => (1, 0),
                };
                if shapes.len() + points > self.report.rois_left || copied > self.report.copies_left
                {
                    self.report.spend(usize::MAX, 0);
                    break;
                }
                found = geometry::shapes(first);
                if let (GraphicType::Ellipse, [Shape::ClosedPolygon(ring)]) =
                    (first.graphic.kind, found.as_slice())
                {
                    self.report.spend(0, size_of_val(ring.as_slice()));
                }
            }
            if found.is_empty() {
                self.report.problems.push(Problem::Unsupported { group: n });
                continue;
            }
            let Some(image) = image else {
                self.report.problems.push(Problem::NoImage { group: n });
                continue;
            };
            shapes.extend(found.into_iter().map(|s| (s, image.clone())));
        }
        // More than one shape in a group share its texts and values.
        let length = |t: &Option<String>| t.as_ref().map_or(0, String::len);
        let mut shared = length(&group.label) + length(&group.finding) + length(&group.comment);
        shared += group
            .measurements
            .iter()
            .map(size_of_measurement)
            .sum::<usize>();
        if let Some((style, label)) = &mut style {
            // Not its points or pixels, though.
            style.shape = Shape::Point(Point::new(0.0, 0.0));
            shared += style.name.len() + style.comments.len() + label.len();
        }
        for (i, (shape, image)) in shapes.into_iter().enumerate() {
            if i > 0 && !self.report.spend(0, shared) {
                return;
            }
            let shape = match (shape, &group.finding) {
                (Shape::Point(at), Some(text)) => {
                    let text = text.clone();
                    Shape::Text { at, text }
                }
                (shape, _) => shape,
            };
            let (roi, label, fidelity) = match &style {
                Some((style, label)) => {
                    let mut roi = style.clone();
                    roi.shape = shape;
                    // The new points are the outline, not handles of a curve.
                    roi.smooth = Some(false);
                    (roi, Some(label.as_str()), Fidelity::Changed)
                }
                None => (self.plain(shape, &group), None, self.without_entry()),
            };
            let next = Group {
                uid: None,
                label: group.label.clone(),
                finding: group.finding.clone(),
                comment: group.comment.clone(),
                measurements: group.measurements.clone(),
                ..Group::default()
            };
            self.add(
                std::mem::replace(&mut group, next),
                image,
                roi,
                label,
                fidelity,
            );
        }
    }

    fn without_entry(&self) -> Fidelity {
        match self.private {
            Private::Newer | Private::Known(_, true) => Fidelity::NewerFormat,
            _ => Fidelity::PublicOnly,
        }
    }

    fn plain(&self, shape: Shape, group: &Group) -> Roi {
        let mut roi = Roi::new(shape);
        roi.smooth = Some(false);
        roi.name = group.label.clone().unwrap_or_default();
        roi.comments = group.comment.clone().unwrap_or_default();
        roi
    }

    /// `label` is the public name as this program wrote it, if it did.
    fn add(
        &mut self,
        group: Group,
        image: ImageRef,
        mut roi: Roi,
        label: Option<&str>,
        fidelity: Fidelity,
    ) {
        let mut text_changed = false;
        if let Some(label) = label {
            let name = group.label.as_deref().unwrap_or_default();
            if name != clean(label) {
                roi.name = name.to_owned();
                text_changed = true;
            }
            let comment = group.comment.unwrap_or_default();
            if comment != clean(&roi.comments) {
                roi.comments = comment;
                text_changed = true;
            }
            if let Shape::Text { text, .. } = &mut roi.shape {
                let finding = group.finding.unwrap_or_default();
                if finding != clean(text) {
                    *text = finding;
                    text_changed = true;
                }
            }
        }
        let loaded = LoadedRoi {
            roi,
            uid: group.uid,
            measurements: group.measurements,
            fidelity,
            text_changed,
        };
        self.report.add(image, loaded);
    }

    fn masks(&mut self, uid: &str) -> Option<&Masks> {
        if !self.files.contains_key(uid) {
            let mut fetched = None;
            if self.files.len() < MAX_FILES && self.file_bytes < MAX_FILE_BYTES {
                fetched = (self.fetch)(uid);
            }
            let size = fetched.as_ref().map_or(0, Vec::len);
            self.file_bytes = self.file_bytes.saturating_add(size);
            let file = fetched
                .and_then(|bytes| data::parse(&bytes.into()).ok())
                .filter(|f| f.metadata().sop_instance_uid.as_deref() == Some(uid))
                .and_then(|f| Masks::open(f).ok());
            if file.is_none() {
                let sop_instance_uid = uid.to_owned();
                let problem = Problem::SegmentationMissing { sop_instance_uid };
                self.report.problems.push(problem);
            }
            self.files.insert(uid.to_owned(), file);
        }
        self.files.get(uid)?.as_ref()
    }

    fn brushes(&mut self, group: Group, mut entry: Option<Entry>, segments: &[Obj]) {
        let n = self.groups;
        // One image named by the report stands for the single frame of a planar ROI. For
        // more frames only the segmentation knows which image belongs to which.
        let only = match group.segment_sources.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        };
        let mut group = Some(group);
        let (mut blank, mut drawn) = (false, false);
        for reference in segments {
            let Some(uid) = text(reference, tags::REFERENCED_SOP_INSTANCE_UID) else {
                self.report
                    .problems
                    .push(Problem::SegmentMissing { group: n });
                continue;
            };
            let numbers = integers(reference, tags::REFERENCED_SEGMENT_NUMBER);
            let named = integers(reference, tags::REFERENCED_FRAME_NUMBER);
            let Some(masks) = self.masks(&uid) else {
                // The private element still knows the pixels.
                let source = group.as_ref().and_then(|g| g.segment_sources.first());
                let source = source.cloned();
                if let (Some(entry), Some(image)) = (entry.take(), source)
                    && let label = entry.label.clone()
                    && let Some(roi) = entry.restore(&mut self.budget)
                    && let Some(group) = group.take()
                {
                    let fidelity = Fidelity::SegmentationMissing;
                    self.add(group, image, roi, Some(&label), fidelity);
                }
                continue;
            };
            let frames = masks.chosen(&numbers, &named);
            let single = frames.len() == 1;
            if frames.is_empty() {
                self.report
                    .problems
                    .push(Problem::SegmentMissing { group: n });
            }
            for frame in frames {
                if self.report.full {
                    return;
                }
                let Some(masks) = self.files.get(&uid).and_then(Option::as_ref) else {
                    break;
                };
                let source = masks.frames[frame as usize].source.clone();
                let Some(pixels) = masks.pixels(frame, &mut self.budget) else {
                    self.report.problems.push(Problem::TooLarge);
                    // Do not try it again for each group that names it.
                    self.files.insert(uid, None);
                    return;
                };
                // An empty brush is an ROI only when this program wrote it.
                if entry.is_none() && pixels.iter().all(|&v| v == 0) {
                    blank = true;
                    continue;
                }
                drawn = true;
                let color = masks.color_of(frame);
                let hash = mask_digest(&pixels, masks.columns, masks.rows);
                let mask = crop(&pixels, masks.columns);
                let source = match single {
                    true => only.clone().or(source),
                    false => source.or(only.clone()),
                };
                let Some(image) = source else {
                    if self.report.spend(1, 0) {
                        let problem = Problem::NoImage { group: n };
                        self.report.problems.push(problem);
                    }
                    continue;
                };
                let group = group.take().unwrap_or_default();
                let old = entry.take().map(|entry| {
                    let unchanged = entry.coordinates == hash;
                    let label = entry.label.clone();
                    (unchanged, label, entry.restore(&mut self.budget))
                });
                match old {
                    Some((true, label, Some(roi))) => {
                        self.add(group, image, roi, Some(&label), Fidelity::Exact);
                    }
                    Some((false, label, Some(mut roi))) => {
                        roi.shape = Shape::Brush(mask);
                        self.add(group, image, roi, Some(&label), Fidelity::Changed);
                    }
                    damaged => {
                        if damaged.is_some() {
                            self.report.problems.push(Problem::PrivateDamaged);
                        }
                        let mut roi = self.plain(Shape::Brush(mask), &group);
                        roi.color = color.unwrap_or(roi.color);
                        let fidelity = self.without_entry();
                        self.add(group, image, roi, None, fidelity);
                    }
                }
            }
        }
        let known = self.report.problems.contains(&Problem::EmptySegmentation);
        if blank && !drawn && !known {
            self.report.problems.push(Problem::EmptySegmentation);
        }
    }
}

fn size_of_measurement(m: &Measurement) -> usize {
    let length = |c: &Code| c.value.len() + c.scheme.len() + c.meaning.len();
    let codes = [
        Some(&m.quantity),
        Some(&m.unit),
        m.derivation.as_ref(),
        m.method.as_ref(),
    ];
    size_of::<Measurement>() + codes.into_iter().flatten().map(length).sum::<usize>()
}

fn measurement(item: &Obj) -> Option<Measurement> {
    let value = items(item, tags::MEASURED_VALUE_SEQUENCE).first();
    let modifier = |name: &Code| {
        items(item, tags::CONTENT_SEQUENCE)
            .iter()
            .find(|c| name_of(c).is_some_and(|n| n.is(name)))
            .and_then(|c| code(c, tags::CONCEPT_CODE_SEQUENCE))
    };
    let number =
        |v| number(v, tags::FLOATING_POINT_VALUE).or_else(|| number(v, tags::NUMERIC_VALUE));
    let unit = value.and_then(|v| code(v, tags::MEASUREMENT_UNITS_CODE_SEQUENCE));
    Some(Measurement {
        quantity: name_of(item)?,
        value: value.and_then(number),
        unit: unit.unwrap_or(codes::NO_UNITS),
        derivation: modifier(&codes::DERIVATION),
        method: modifier(&codes::METHOD),
    })
}

/// A binary segmentation.
struct Masks {
    file: DicomFile,
    columns: u32,
    rows: u32,
    frames: Vec<MaskFrame>,
    /// Frames of each segment.
    frames_of: HashMap<u32, Vec<u32>>,
    segments: HashMap<u32, Segment>,
}

struct MaskFrame {
    segment: Option<u32>,
    source: Option<ImageRef>,
}

struct Segment {
    label: String,
    color: Option<[f32; 3]>,
    uid: Option<String>,
}

impl Masks {
    fn open(file: DicomFile) -> Result<Self, ReadError> {
        let obj = file.data_set();
        let kind = text(obj, tags::SEGMENTATION_TYPE);
        // To find a frame in compressed data can mean to look through all of it. A bit for
        // each pixel is not compressed in practice.
        if !NATIVE.contains(&file.metadata().transfer_syntax_uid.as_str()) {
            return Err(ReadError::SegmentationType);
        }
        // Rows and columns have 16 bits, and `pixels` counts them before it decodes.
        let image = file.image().map_err(ReadError::Dicom)?;
        if kind.as_deref() != Some("BINARY") || image.bits_allocated != 1 {
            return Err(ReadError::SegmentationType);
        }
        let group = |i: usize| items(obj, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE).get(i);
        let shared = items(obj, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE).first();
        // The number of frames is only a claim, but there is an item for each.
        let frames = (0..image.frames as usize).map_while(|i| {
            let find = |tag| {
                let own = group(i).and_then(|g| items(g, tag).first());
                own.or_else(|| items(shared?, tag).first())
            };
            if i > 0 {
                group(i)?;
            }
            Some(MaskFrame {
                segment: find(tags::SEGMENT_IDENTIFICATION_SEQUENCE)
                    .and_then(|s| integer(s, tags::REFERENCED_SEGMENT_NUMBER)),
                source: find(tags::DERIVATION_IMAGE_SEQUENCE)
                    .and_then(|d| items(d, tags::SOURCE_IMAGE_SEQUENCE).first())
                    .and_then(image_ref)
                    .map(|(image, _)| image),
            })
        });
        let frames: Vec<MaskFrame> = frames.collect();
        let mut frames_of = HashMap::<u32, Vec<u32>>::new();
        for (i, segment) in (0..).zip(frames.iter().map(|f| f.segment)) {
            if let Some(segment) = segment {
                frames_of.entry(segment).or_default().push(i);
            }
        }
        let segments = items(obj, tags::SEGMENT_SEQUENCE).iter().filter_map(|s| {
            let lab = integers(s, tags::RECOMMENDED_DISPLAY_CIE_LAB_VALUE);
            let lab: Option<Vec<u16>> = lab.iter().map(|&v| u16::try_from(v).ok()).collect();
            let color = lab.and_then(|v| <[u16; 3]>::try_from(v).ok());
            let segment = Segment {
                label: text(s, tags::SEGMENT_LABEL).unwrap_or_default(),
                color: color.map(from_cielab),
                uid: text(s, tags::TRACKING_UID).filter(|uid| data::is_uid(uid)),
            };
            Some((integer(s, tags::SEGMENT_NUMBER)?, segment))
        });
        let segments = segments.collect();
        Ok(Masks {
            columns: image.columns,
            rows: image.rows,
            frames,
            frames_of,
            segments,
            file,
        })
    }

    /// Frames that a reference means. An empty list stands for all.
    fn chosen(&self, segments: &[u32], frames: &[u32]) -> Vec<u32> {
        // One more than can be used, so that it is noticed.
        let most = MAX_ROIS + 1;
        if frames.is_empty() {
            let of = |s| self.frames_of.get(s).into_iter().flatten().copied();
            return match segments {
                [] => (0..).take(self.frames.len().min(most)).collect(),
                _ => segments.iter().flat_map(of).take(most).collect(),
            };
        }
        let segments: HashSet<u32> = segments.iter().copied().collect();
        let right = |f: &u32| {
            let segment = self.frames.get(*f as usize).map(|f| f.segment);
            let any = segments.is_empty();
            segment.is_some_and(|s| any || s.is_some_and(|s| segments.contains(&s)))
        };
        let frames = frames.iter().filter_map(|f| f.checked_sub(1));
        frames.filter(right).take(most).collect()
    }

    /// 0 or 1 for each pixel. `None` over the limit or if the pixel data is cut short.
    fn pixels(&self, frame: u32, budget: &mut usize) -> Option<Vec<u8>> {
        let size = (self.columns as usize).checked_mul(self.rows as usize)?;
        *budget = budget.checked_sub(size)?;
        let stored = self.file.decode_stored(frame).ok()?;
        (stored.data.len() == size).then_some(stored.data)
    }

    fn color_of(&self, frame: u32) -> Option<[f32; 3]> {
        let segment = self.frames.get(frame as usize)?.segment?;
        self.segments.get(&segment)?.color
    }

    /// Each frame as an ROI.
    fn all(mut self, report: &mut Report) {
        let mut budget = MAX_MASK_PIXELS;
        let (mut blank, before) = (0, report.problems.len());
        for i in 0..self.frames.len() {
            if report.full {
                return;
            }
            let Some(pixels) = self.pixels(i as u32, &mut budget) else {
                report.problems.push(Problem::TooLarge);
                return;
            };
            // Many programs write a frame for each image, also where there is nothing.
            if pixels.iter().all(|&v| v == 0) {
                blank += 1;
                continue;
            }
            let source = self.frames[i].source.take();
            let Some(image) = source else {
                report.problems.push(Problem::NoImage { group: i });
                continue;
            };
            let mut roi = Roi::new(Shape::Brush(crop(&pixels, self.columns)));
            let segment = self.frames[i].segment;
            let segment = segment.and_then(|s| self.segments.get_mut(&s));
            let mut uid = None;
            if let Some(segment) = segment {
                if !report.spend(0, segment.label.len()) {
                    return;
                }
                roi.name.clone_from(&segment.label);
                roi.color = segment.color.unwrap_or(roi.color);
                uid = segment.uid.take();
            }
            let loaded = LoadedRoi {
                roi,
                uid,
                measurements: Vec::new(),
                fidelity: Fidelity::PublicOnly,
                text_changed: false,
            };
            report.add(image, loaded);
        }
        if blank == self.frames.len() && report.problems.len() == before {
            report.problems.push(Problem::EmptySegmentation);
        }
    }
}

/// The smallest mask that holds all pixels that are set.
fn crop(pixels: &[u8], columns: u32) -> Mask {
    let width = columns.max(1) as usize;
    let (mut left, mut right, mut top, mut bottom) = (width, 0, usize::MAX, 0);
    for (row, line) in pixels.chunks(width).enumerate() {
        let Some(first) = line.iter().position(|&v| v != 0) else {
            continue;
        };
        let last = line.iter().rposition(|&v| v != 0).unwrap_or(first);
        (left, right) = (left.min(first), right.max(last + 1));
        (top, bottom) = (top.min(row), row + 1);
    }
    if right == 0 {
        return Mask::empty();
    }
    let lines = pixels.chunks(width).take(bottom).skip(top);
    let data = lines.flat_map(|l| &l[left..right]).copied().collect();
    let size = |v: usize| u32::try_from(v).unwrap_or(0);
    let place = |v: usize| i32::try_from(v).unwrap_or(0);
    let (width, height) = (size(right - left), size(bottom - top));
    Mask::new(place(left), place(top), width, height, data).unwrap_or_else(Mask::empty)
}
