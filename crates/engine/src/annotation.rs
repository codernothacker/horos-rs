//! Text on top of the image: corner fields, orientation letters, value under the cursor and
//! the scale bar.

use std::f64::consts::TAU;
use std::fmt;

use serde::{Deserialize, Serialize};
use viewer_dicom_core::{ImageSides, LocalTime};
use viewer_types::{Pixels, PlaneGeometry, Vec3, VoiFunction, dot, person_name};

use crate::source::{FrameHeader, JoinedHow, LoadedFrame, PixelUnit};
use crate::spatial::Slice;
use crate::unit::DisplayUnit;
use crate::view::ViewTransform;
use crate::viewport::Viewport;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AnnotationField {
    PatientName,
    PatientId,
    PatientBirthDate,
    PatientSex,
    AccessionNumber,
    StudyDescription,
    StudyDate,
    /// When the image was acquired. Where the file does not say, its content, series or study
    /// time, and which one it is.
    ImageTime,
    Modality,
    SeriesDescription,
    SeriesNumber,
    /// Place in the series, and how many images there are.
    Image,
    /// The number that the scanner gave the image, which reports quote. Shown only when it is
    /// not its place in the series.
    Instance,
    ImageSize,
    /// In screen pixels.
    ViewSize,
    Window,
    Zoom,
    /// Shown only when the image is rotated.
    Rotation,
    /// Left or right of a pair, and how a projection was taken: `Left CC`.
    Projection,
    /// Shown only when compression has lost something.
    Lossy,
    Thickness,
    /// Coordinate of the image centre on the patient axis nearest to the slice normal.
    Location,
}

impl AnnotationField {
    /// In the order of the usual corners.
    pub const ALL: [Self; 22] = [
        Self::ImageSize,
        Self::ViewSize,
        Self::Window,
        Self::PatientName,
        Self::PatientId,
        Self::PatientBirthDate,
        Self::PatientSex,
        Self::AccessionNumber,
        Self::StudyDescription,
        Self::StudyDate,
        Self::Modality,
        Self::SeriesNumber,
        Self::SeriesDescription,
        Self::Zoom,
        Self::Rotation,
        Self::Projection,
        Self::Lossy,
        Self::Image,
        Self::Instance,
        Self::Thickness,
        Self::Location,
        Self::ImageTime,
    ];

    /// For a list to choose from.
    pub fn name(self) -> &'static str {
        match self {
            Self::PatientName => "Patient name",
            Self::PatientId => "Patient ID",
            Self::PatientBirthDate => "Date of birth",
            Self::PatientSex => "Sex",
            Self::AccessionNumber => "Accession number",
            Self::StudyDescription => "Study description",
            Self::StudyDate => "Study date",
            Self::ImageTime => "Date and time of the image",
            Self::Modality => "Modality",
            Self::SeriesDescription => "Series description",
            Self::SeriesNumber => "Series number",
            Self::Image => "Image number",
            Self::Instance => "Instance number",
            Self::ImageSize => "Image size",
            Self::ViewSize => "View size",
            Self::Window => "Window level and width",
            Self::Zoom => "Zoom",
            Self::Rotation => "Rotation angle",
            Self::Projection => "Side and projection",
            Self::Lossy => "Lossy compression",
            Self::Thickness => "Slice thickness",
            Self::Location => "Slice location",
        }
    }

    /// Whose image it is, which one, and how its values came about can be moved, but not taken
    /// away.
    pub fn is_fixed(self) -> bool {
        self.rank() == 0
    }

    /// The patient, the study or the series, which is the same on all images of a series.
    pub fn is_of_series(self) -> bool {
        self.identifies()
            || matches!(
                self,
                Self::StudyDescription
                    | Self::Modality
                    | Self::SeriesNumber
                    | Self::SeriesDescription
            )
    }

    fn identifies(self) -> bool {
        matches!(
            self,
            Self::PatientName
                | Self::PatientId
                | Self::PatientBirthDate
                | Self::PatientSex
                | Self::AccessionNumber
        )
    }

    /// Says when it was, or is free text, which can name somebody.
    fn describes(self) -> bool {
        matches!(
            self,
            Self::StudyDate | Self::ImageTime | Self::StudyDescription | Self::SeriesDescription
        )
    }

    /// How soon a line is left out when there is little room: the highest number first, and
    /// 0 never. Who it is, which image, and how the grey values came about always stay.
    fn rank(self) -> u8 {
        match self {
            Self::PatientName | Self::Image | Self::Instance | Self::Window => 0,
            Self::Lossy | Self::Projection => 0,
            Self::PatientId | Self::PatientBirthDate => 1,
            Self::StudyDate | Self::ImageTime | Self::Rotation => 2,
            Self::Location | Self::SeriesNumber => 3,
            Self::Modality => 4,
            Self::SeriesDescription | Self::PatientSex => 5,
            Self::StudyDescription | Self::Thickness => 6,
            Self::Zoom => 7,
            Self::AccessionNumber => 8,
            Self::ImageSize | Self::ViewSize => 9,
        }
    }
}

/// Lines of fields per corner. Fields on one line are separated by spaces, and empty ones
/// are left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotationLayout {
    pub top_left: Vec<Vec<AnnotationField>>,
    pub top_right: Vec<Vec<AnnotationField>>,
    pub bottom_left: Vec<Vec<AnnotationField>>,
    pub bottom_right: Vec<Vec<AnnotationField>>,
}

impl AnnotationLayout {
    /// In one of the corners.
    pub fn has(&self, field: AnnotationField) -> bool {
        let corners = [
            &self.top_left,
            &self.top_right,
            &self.bottom_left,
            &self.bottom_right,
        ];
        corners.into_iter().flatten().flatten().any(|f| *f == field)
    }
}

impl Default for AnnotationLayout {
    /// As in Horos: sizes and window at the top left, patient, study and series at the top
    /// right, zoom, image and position at the bottom left, its time at the bottom right.
    fn default() -> Self {
        use AnnotationField::*;
        Self {
            top_left: vec![vec![ImageSize], vec![ViewSize], vec![Window]],
            top_right: vec![
                vec![PatientName],
                vec![PatientId],
                vec![PatientBirthDate, PatientSex],
                vec![AccessionNumber],
                vec![StudyDescription],
                vec![Modality, SeriesNumber, SeriesDescription],
            ],
            bottom_left: vec![
                vec![Zoom, Rotation],
                vec![Projection],
                vec![Lossy],
                vec![Image],
                vec![Instance],
                vec![Thickness, Location],
            ],
            bottom_right: vec![vec![ImageTime]],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Identity {
    #[default]
    Show,
    /// Leaves out every patient field and the accession number. Study and series
    /// descriptions stay; pixels and descriptions can still contain a name.
    Hide,
    /// Also the date and time, and the descriptions of study and series, for pictures that
    /// leave the house.
    HideAll,
}

#[derive(Clone, Copy, Debug)]
pub struct AnnotationInput<'a> {
    pub header: &'a FrameHeader,
    pub viewport: &'a Viewport,
    pub identity: Identity,
}

/// Lines from top to bottom for each corner.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Annotations {
    pub top_left: Vec<String>,
    pub top_right: Vec<String>,
    pub bottom_left: Vec<String>,
    pub bottom_right: Vec<String>,
}

/// A line of a corner, and how much it matters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotationLine {
    pub text: String,
    /// See [`crate::fit_text`]. That of its most important field.
    pub rank: u8,
}

/// Lines from top to bottom at the top left, top right, bottom left and bottom right.
pub fn annotation_lines(
    layout: &AnnotationLayout,
    input: &AnnotationInput,
) -> [Vec<AnnotationLine>; 4] {
    [
        &layout.top_left,
        &layout.top_right,
        &layout.bottom_left,
        &layout.bottom_right,
    ]
    .map(|lines| {
        let line = |fields: &Vec<AnnotationField>| {
            let filled = |f: &AnnotationField| Some((annotation_field(*f, input)?, f.rank()));
            let (texts, ranks): (Vec<_>, Vec<_>) = fields.iter().filter_map(filled).unzip();
            Some(AnnotationLine {
                text: texts.join(" "),
                rank: ranks.into_iter().min()?,
            })
        };
        lines.iter().filter_map(line).collect()
    })
}

pub fn annotate(layout: &AnnotationLayout, input: &AnnotationInput) -> Annotations {
    let [top_left, top_right, bottom_left, bottom_right] = annotation_lines(layout, input)
        .map(|lines| lines.into_iter().map(|line| line.text).collect());
    Annotations {
        top_left,
        top_right,
        bottom_left,
        bottom_right,
    }
}

/// The text of one field, or nothing when the files do not say it.
pub fn annotation_field(which: AnnotationField, input: &AnnotationInput) -> Option<String> {
    let hidden = match input.identity {
        Identity::Show => false,
        Identity::Hide => which.identifies(),
        Identity::HideAll => which.identifies() || which.describes(),
    };
    if hidden {
        return None;
    }
    let (header, viewport) = (input.header, input.viewport);
    let file = &header.file;
    let text = match which {
        AnnotationField::PatientName => person_name(file.patient_name.as_deref()?),
        AnnotationField::PatientId => file.patient_id.clone()?,
        AnnotationField::PatientBirthDate => date(file.patient_birth_date.as_deref()?),
        AnnotationField::PatientSex => file.patient_sex.clone()?,
        AnnotationField::AccessionNumber => file.accession_number.clone()?,
        AnnotationField::StudyDescription => file.study_description.clone()?,
        AnnotationField::StudyDate => {
            let day = date(file.study_date.as_deref()?);
            match file.study_time.as_deref().and_then(clock) {
                Some(time) => format!("{day} {time}"),
                None => day,
            }
        }
        AnnotationField::ImageTime => image_time(header)?,
        AnnotationField::Modality => file.modality.clone()?,
        AnnotationField::SeriesDescription => file.series_description.clone()?,
        AnnotationField::SeriesNumber => format!("Se: {}", file.series_number?),
        AnnotationField::Image => {
            let (frame, count) = (viewport.state().frame, viewport.frame_count());
            match header.slab.as_ref().and_then(|s| s.place(frame, count)) {
                Some((images, thick)) => format!("Im: {images}/{count} {thick}"),
                None => format!("Im: {}/{count}", frame + 1),
            }
        }
        AnnotationField::Instance => instance(header, viewport)?,
        AnnotationField::ImageSize => {
            format!("Image size: {} x {}", header.width, header.height)
        }
        AnnotationField::ViewSize => {
            let [width, height] = viewport.size();
            format!("View size: {width:.0} x {height:.0}")
        }
        AnnotationField::Window => {
            // The numbers of a product have no meaning for anybody.
            if header
                .joined
                .as_ref()
                .is_some_and(|j| j.how == JoinedHow::Times)
            {
                return None;
            }
            let w = viewport.windowing()?.window;
            if let Some(unit) = DisplayUnit::of_pet(header) {
                return Some(unit.window(w));
            }
            let whole = w.center.fract() == 0.0 && w.width.fract() == 0.0;
            let decimals = match w.width {
                _ if whole => 0,
                width if width >= 50.0 => 0,
                width if width >= 1.0 => 2,
                _ => 4,
            };
            // The same numbers look different with another function.
            let sigmoid = |f| f == Some(VoiFunction::Sigmoid);
            let used = viewport.windowing().map(|w| w.function);
            let function = match (sigmoid(viewport.file_function()), sigmoid(used)) {
                (_, true) => " SIGMOID",
                (true, false) => " linear, not SIGMOID as in the file",
                (false, false) => "",
            };
            let (center, width) = (w.center, w.width);
            format!("WL: {center:.decimals$} WW: {width:.decimals$}{function}")
        }
        AnnotationField::Zoom => format!("Zoom: {:.0}%", viewport.view()?.zoom * 100.0),
        AnnotationField::Rotation => {
            let degrees = (viewport.state().rotation / TAU * 360.0).round() % 360.0;
            if degrees == 0.0 {
                return None;
            }
            format!("Angle: {degrees}°")
        }
        AnnotationField::Projection => {
            let side = match file.laterality {
                Some('L') => "Left",
                Some('R') => "Right",
                Some('B') => "Both sides",
                _ => "",
            };
            let view = file.projection.as_deref().unwrap_or("");
            format!("{side} {view}").trim().to_owned()
        }
        AnnotationField::Lossy if !file.lossy => return None,
        AnnotationField::Lossy => match file.lossy_ratio.filter(|r| *r > 1.0) {
            Some(ratio) => format!("Lossy compression {:.0}:1", ratio),
            None => "Lossy compression".into(),
        },
        AnnotationField::Thickness => format!("Thickness: {}", length(header.slice_thickness?)),
        AnnotationField::Location => {
            let first = location(header, header.geometry)?;
            let last = header.slab.as_ref().and_then(|s| s.last);
            match last.and_then(|plane| location(header, Some(plane))) {
                Some(last) => format!("Location: {first:.2} to {last:.2} mm"),
                None => format!("Location: {first:.2} mm"),
            }
        }
    };
    (!text.is_empty()).then_some(text)
}

/// How thick the slice is and where, how large it is shown, and what sets apart the series of
/// an MR. In few words, the most important ones first, for one line.
pub fn slice_words(header: &FrameHeader, viewport: &Viewport) -> Vec<String> {
    let mut words = Vec::new();
    // Zero and less are entered for "not known".
    let thickness = header.slice_thickness.filter(|t| *t > 0.0);
    words.extend(thickness.map(|t| format!("{} thick", length(t))));
    let at = location(header, header.geometry);
    let last = header.slab.as_ref().and_then(|s| s.last);
    let to = last.and_then(|plane| location(header, Some(plane)));
    words.extend(at.map(|first| match to {
        Some(last) => format!("at {first:.1} to {last:.1} mm"),
        None => format!("at {first:.1} mm"),
    }));
    if let Some(view) = viewport.view() {
        words.push(format!("zoom {:.0}%", view.zoom * 100.0));
    }
    if header.file.modality.as_deref() == Some("MR") {
        // Up to two decimals, and none that are zero.
        let short = |v: f64| (v * 100.0).round() / 100.0;
        let info = &header.acquisition;
        for (name, value) in [("TR", info.repetition_time_ms), ("TE", info.echo_time_ms)] {
            words.extend(value.map(|v| format!("{name} {}", short(v))));
        }
    }
    words
}

fn image_time(header: &FrameHeader) -> Option<String> {
    let (file, info) = (&header.file, &header.acquisition);
    if let Some(time) = info.acquisition_time {
        return Some(time.to_string());
    }
    let others = [("Content", info.content_time), ("Series", info.series_time)];
    if let Some((name, time)) = others.into_iter().find_map(|(n, t)| Some((n, t?))) {
        return Some(format!("{name}: {time}"));
    }
    let day = file.study_date.as_deref()?;
    let time = file.study_time.as_deref();
    Some(match time.and_then(|t| LocalTime::from_da_tm(day, t)) {
        Some(time) => format!("Study: {time}"),
        None => format!("Study: {}", date(day)),
    })
}

fn instance(header: &FrameHeader, viewport: &Viewport) -> Option<String> {
    // A slab is made of several images.
    if header.slab.is_some() {
        return None;
    }
    let file = &header.file;
    let (place, frame) = (viewport.state().frame + 1, header.frame as usize + 1);
    if file.frame_count <= 1 {
        let number = file.instance_number?;
        return (usize::try_from(number) != Ok(place)).then(|| format!("Instance: {number}"));
    }
    if viewport.frame_count() == file.frame_count as usize {
        return (frame != place).then(|| format!("Frame: {frame}"));
    }
    let number = file.instance_number?;
    Some(format!("Instance: {number} Frame: {frame}"))
}

fn location(header: &FrameHeader, plane: Option<PlaneGeometry>) -> Option<f64> {
    let Some(plane) = plane else {
        return header.slice_location;
    };
    let slice = Slice {
        plane,
        size: [header.width, header.height],
        thickness: None,
    };
    let (center, normal) = (slice.center(), slice.normal());
    // The later axis wins a tie, so that a 45 degree plane counts as axial.
    let axis = (0..3).max_by(|a, b| normal[*a].abs().total_cmp(&normal[*b].abs()))?;
    Some(center[axis])
}

fn length(mm: f64) -> String {
    if mm < 0.1 {
        format!("{:.1} µm", mm * 1000.0)
    } else {
        format!("{mm:.2} mm")
    }
}

/// `YYYYMMDD` to `YYYY-MM-DD`; anything else is shown as it is.
fn date(value: &str) -> String {
    if value.len() == 8 && value.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..])
    } else {
        value.to_owned()
    }
}

/// `HHMM...` to `HH:MM`.
fn clock(value: &str) -> Option<String> {
    let digits = value.get(..4)?;
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| format!("{}:{}", &digits[..2], &digits[2..]))
}

/// Letters for a direction in patient space, the strongest first: L, R, A, P, H (head) and
/// F (feet). Components under 0.2 of the length are left out.
pub fn direction_label(direction: Vec3) -> String {
    let length = dot(direction, direction).sqrt();
    if !(length > 0.0 && length.is_finite()) {
        return String::new();
    }
    // Rounded, so that equal components always come in the same order.
    let mut parts: Vec<(i64, char)> = [('L', 'R'), ('P', 'A'), ('H', 'F')]
        .into_iter()
        .zip(direction)
        .map(|((positive, negative), v)| {
            let strength = (v.abs() / length * 1e6).round() as i64;
            (strength, if v < 0.0 { negative } else { positive })
        })
        .filter(|(strength, _)| *strength > 200_000)
        .collect();
    parts.sort_by_key(|(strength, _)| -strength);
    parts.into_iter().map(|(_, letter)| letter).collect()
}

/// Patient direction at each edge of the viewport.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EdgeLabels {
    pub left: String,
    pub right: String,
    pub top: String,
    pub bottom: String,
}

impl EdgeLabels {
    /// For images whose sides are only a guess: each letter with a question mark.
    pub fn doubted(self, doubt: bool) -> Self {
        let mark = |text: String| match doubt && !text.is_empty() {
            true => text + "?",
            false => text,
        };
        Self {
            left: mark(self.left),
            right: mark(self.right),
            top: mark(self.top),
            bottom: mark(self.bottom),
        }
    }
}

/// Follows flips and rotation, because it is computed from the transform on screen.
pub fn edge_labels(plane: &PlaneGeometry, view: &ViewTransform) -> EdgeLabels {
    let map = view.screen_to_pixel([0.0; 2]);
    let patient = |screen: [f64; 2]| -> Vec3 {
        let [c, r] = map.vector(screen);
        std::array::from_fn(|i| {
            plane.row_dir[i] * c * plane.col_spacing + plane.col_dir[i] * r * plane.row_spacing
        })
    };
    EdgeLabels {
        left: direction_label(patient([-1.0, 0.0])),
        right: direction_label(patient([1.0, 0.0])),
        top: direction_label(patient([0.0, -1.0])),
        bottom: direction_label(patient([0.0, 1.0])),
    }
}

/// The letters for any image: from its position or its orientation, or else from what the file
/// says about its rows and columns. Empty when nothing usable is known.
///
/// Between two quarter turns the letters of both directions are combined as for a calculated
/// direction. When the file gives several letters for one direction their shares are not known,
/// and nothing is shown until the image is turned to an edge again. Letters that are only a
/// guess have a question mark.
pub fn header_edge_labels(header: &FrameHeader, view: &ViewTransform) -> EdgeLabels {
    stated_edge_labels(header, view).doubted(header.file.sides_unknown)
}

fn stated_edge_labels(header: &FrameHeader, view: &ViewTransform) -> EdgeLabels {
    // A direction needs neither a place nor a real spacing.
    let plane = |[row_dir, col_dir]: [Vec3; 2]| PlaneGeometry {
        origin: [0.0; 3],
        row_dir,
        col_dir,
        col_spacing: 1.0,
        row_spacing: view.pixel_aspect,
    };
    if let Some(geometry) = &header.geometry {
        return edge_labels(geometry, view);
    }
    match &header.sides {
        None => EdgeLabels::default(),
        Some(ImageSides::Vectors(vectors)) => edge_labels(&plane(*vectors), view),
        Some(ImageSides::Letters(letters)) => {
            let axes = letters.each_ref().map(|l| axis(l));
            match axes {
                [Some(row), Some(column)] => edge_labels(&plane([row, column]), view),
                _ => stated_labels(letters, view),
            }
        }
    }
}

/// The direction of a single letter.
fn axis(letter: &str) -> Option<Vec3> {
    Some(match letter {
        "L" => [1.0, 0.0, 0.0],
        "R" => [-1.0, 0.0, 0.0],
        "P" => [0.0, 1.0, 0.0],
        "A" => [0.0, -1.0, 0.0],
        "H" => [0.0, 0.0, 1.0],
        "F" => [0.0, 0.0, -1.0],
        _ => return None,
    })
}

fn stated_labels(letters: &[String; 2], view: &ViewTransform) -> EdgeLabels {
    let opposite = |letters: &str| -> String {
        let other = |c| match c {
            'L' => 'R',
            'R' => 'L',
            'A' => 'P',
            'P' => 'A',
            'H' => 'F',
            'F' => 'H',
            other => other,
        };
        letters.chars().map(other).collect()
    };
    let map = view.screen_to_pixel([0.0; 2]);
    let label = |screen: [f64; 2]| {
        let [c, r] = map.vector(screen);
        // In units of length, not of pixels.
        let along = [c, r * view.pixel_aspect];
        let length = along[0].hypot(along[1]);
        // As far from the axis as a component is left out in `direction_label`.
        let i = usize::from(along[1].abs() > along[0].abs());
        if along[1 - i].abs() > 0.2 * length || !length.is_finite() {
            return String::new();
        }
        if along[i] < 0.0 {
            opposite(&letters[i])
        } else {
            letters[i].clone()
        }
    };
    EdgeLabels {
        left: label([-1.0, 0.0]),
        right: label([1.0, 0.0]),
        top: label([0.0, -1.0]),
        bottom: label([0.0, 1.0]),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProbeValue {
    Gray {
        value: f32,
        unit: PixelUnit,
        /// SUVbw, when the value itself is in another unit and can be converted.
        suv: Option<f64>,
    },
    Rgb([u8; 3]),
}

/// The pixel under the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    /// Zero-based.
    pub column: u32,
    pub row: u32,
    pub value: ProbeValue,
    /// Patient position of the cursor itself, not of the pixel centre.
    pub position: Option<Vec3>,
}

/// `Display` gives for example `X: 12 Y: 40 Value: -32 HU`.
impl fmt::Display for Probe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "X: {} Y: {} Value: ", self.column, self.row)?;
        match &self.value {
            ProbeValue::Rgb([r, g, b]) => write!(f, "R:{r} G:{g} B:{b}"),
            ProbeValue::Gray { value, unit, suv } => {
                if value.fract() == 0.0 && *unit != PixelUnit::SuvBodyWeight {
                    write!(f, "{value}")?;
                } else {
                    write!(f, "{value:.2}")?;
                }
                if !unit.label().is_empty() {
                    write!(f, " {}", unit.label())?;
                }
                match suv {
                    Some(suv) => write!(f, " SUV: {suv:.2}"),
                    None => Ok(()),
                }
            }
        }
    }
}

/// The stored pixel that contains an image coordinate, without interpolation. `None` outside
/// the image.
pub fn probe(loaded: &LoadedFrame, pixel: [f64; 2]) -> Option<Probe> {
    let (frame, header) = (&loaded.frame, &loaded.header);
    let [column, row] = pixel.map(|v| (v + 0.5).floor());
    let inside = |v: f64, size: u32| v >= 0.0 && v < f64::from(size);
    if !inside(column, frame.width) || !inside(row, frame.height) {
        return None;
    }
    let (column, row) = (column as u32, row as u32);
    let index = row as usize * frame.width as usize + column as usize;
    let value = match &frame.pixels {
        Pixels::Gray(values) => {
            let value = *values.get(index)?;
            let known = header.unit == PixelUnit::SuvBodyWeight;
            ProbeValue::Gray {
                value,
                unit: header.unit.clone(),
                suv: header
                    .suv_factor
                    .filter(|_| !known)
                    .map(|factor| f64::from(value) * factor),
            }
        }
        Pixels::Rgba8(bytes) => {
            let [r, g, b, _] = *bytes.as_chunks::<4>().0.get(index)?;
            ProbeValue::Rgb([r, g, b])
        }
    };
    Some(Probe {
        column,
        row,
        value,
        position: frame
            .geometry
            .map(|g| g.pixel_to_patient(pixel[0], pixel[1])),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScaleBar {
    pub mm: f64,
    /// Length on screen, in any direction.
    pub pixels: f64,
    /// For example `5 cm`.
    pub label: String,
}

/// The longest bar of 1, 2 or 5 times a power of ten that fits in `max_pixels`. `spacing` is
/// [`FrameHeader::pixel_spacing`]. When [`FrameHeader::spacing_at_detector`] is set the length
/// holds at the detector, and the UI should say so.
pub fn scale_bar(spacing: [f64; 2], view: &ViewTransform, max_pixels: f64) -> Option<ScaleBar> {
    // The same in both directions, because the view makes up for unequal spacing.
    let per_mm = view.zoom / spacing[0];
    let limit = max_pixels / per_mm * (1.0 + 1e-9);
    if !(limit.is_finite() && limit > 0.0 && per_mm > 0.0) {
        return None;
    }
    let decade = 10f64.powf(limit.log10().floor());
    let mm = [5.0, 2.0, 1.0]
        .map(|n| n * decade)
        .into_iter()
        .find(|mm| *mm <= limit)
        .unwrap_or(decade);
    let tidy = |v: f64| (v * 1e6).round() / 1e6;
    let label = if mm >= 9.999 {
        format!("{} cm", tidy(mm / 10.0))
    } else if mm >= 0.999 {
        format!("{} mm", tidy(mm))
    } else {
        format!("{} µm", tidy(mm * 1000.0))
    };
    Some(ScaleBar {
        mm,
        pixels: mm * per_mm,
        label,
    })
}
