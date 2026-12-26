//! What can set two images at one position apart: time, cardiac phase, echo, diffusion and
//! other settings of the scanner.

use viewer_dicom_core::LocalTime;
use viewer_dicom_core::dicom_object::{InMemDicomObject, Tag};
use viewer_types::{Vec3, dot};

const SHARED_GROUPS: Tag = Tag(0x5200, 0x9229);
const FRAME_GROUPS: Tag = Tag(0x5200, 0x9230);
const FRAME_CONTENT: Tag = Tag(0x0020, 0x9111);
const CARDIAC_SYNCHRONIZATION: Tag = Tag(0x0018, 0x9118);
const MR_ECHO: Tag = Tag(0x0018, 0x9114);
const MR_DIFFUSION: Tag = Tag(0x0018, 0x9117);
const GRADIENT_DIRECTION: Tag = Tag(0x0018, 0x9076);
const MR_MODIFIER: Tag = Tag(0x0018, 0x9115);
const MR_TIMING: Tag = Tag(0x0018, 0x9112);
const CT_X_RAY: Tag = Tag(0x0018, 0x9325);
/// MR, CT and PET Image Frame Type Sequence.
const FRAME_TYPES: [Tag; 3] = [
    Tag(0x0018, 0x9226),
    Tag(0x0018, 0x9329),
    Tag(0x0018, 0x9751),
];

/// How one frame was acquired. A field is `None` when the file does not tell or its value
/// cannot be read. In enhanced files the functional groups of the frame come first, then the
/// shared ones, then the attributes of the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AcquisitionInfo {
    /// After the R wave, ms. Trigger Time, or Nominal Cardiac Trigger Delay Time. Some
    /// scanners store the time since the start of a dynamic series here.
    pub trigger_time_ms: Option<f64>,
    /// Nominal Percentage of Cardiac Phase, of the R-R interval.
    pub cardiac_phase_percent: Option<f64>,
    /// Start of the acquisition on the clock of the scanner, from the Frame Acquisition
    /// DateTime, Acquisition DateTime, or Acquisition Date and Time. Needs a date.
    pub acquisition_time: Option<LocalTime>,
    /// Offset from UTC that comes with `acquisition_time`, in minutes. Clocks may be compared
    /// only when it is the same.
    pub acquisition_utc_offset_min: Option<i32>,
    /// When the pixels were made, which for a reconstruction is not when they were acquired.
    /// Content Date and Time.
    pub content_time: Option<LocalTime>,
    /// Series Date and Time.
    pub series_time: Option<LocalTime>,
    /// Of PET, since the reference of the series, ms.
    pub frame_reference_time_ms: Option<f64>,
    pub temporal_position_identifier: Option<i64>,
    /// Of enhanced files.
    pub temporal_position_index: Option<i64>,
    /// Acquisition Number, or Frame Acquisition Number.
    pub acquisition_number: Option<i64>,
    /// Echo Time, or Effective Echo Time.
    pub echo_time_ms: Option<f64>,
    /// Between two excitations.
    pub repetition_time_ms: Option<f64>,
    /// First value of Echo Number(s).
    pub echo_number: Option<i64>,
    /// s/mm². 0 where the file says that there is no diffusion weighting.
    pub b_value: Option<f64>,
    /// Unit vector in patient space. `None` also without a direction, as for b = 0.
    pub gradient_direction: Option<Vec3>,
    /// Something in the file, not necessarily the b-value, tells of diffusion weighting.
    pub diffusion: bool,
    pub inversion_time_ms: Option<f64>,
    pub flip_angle_deg: Option<f64>,
    pub kvp: Option<f64>,
    /// Frame Type, or Image Type.
    pub image_type: Option<String>,
    pub convolution_kernel: Option<String>,
}

type Obj = InMemDicomObject;

fn items(obj: &Obj, tag: Tag) -> &[Obj] {
    obj.get(tag).and_then(|e| e.items()).unwrap_or(&[])
}

fn text(obj: &Obj, tag: Tag) -> Option<String> {
    let value = obj.get(tag)?.to_str().ok()?;
    let value = value.trim_matches(['\0', ' ']);
    (!value.is_empty()).then(|| value.to_owned())
}

/// Finite values only; nothing when one of them is not a number.
fn numbers(obj: &Obj, tag: Tag) -> Option<Vec<f64>> {
    let values = obj.get(tag)?.to_multi_float64().ok()?;
    (!values.is_empty() && values.iter().all(|v| v.is_finite())).then_some(values)
}

fn number(obj: &Obj, tag: Tag) -> Option<f64> {
    numbers(obj, tag)?.first().copied()
}

fn whole(obj: &Obj, tag: Tag) -> Option<i64> {
    // The largest number that a tag here can hold has 32 bits.
    number(obj, tag)
        .filter(|v| v.fract() == 0.0 && v.abs() <= 4_294_967_296.0)
        .map(|v| v as i64)
}

/// A DT value with date and hour, and its offset from UTC in minutes.
fn date_time(value: &str) -> Option<(LocalTime, Option<i32>)> {
    let (clock, offset) = match value.find(['+', '-']) {
        Some(at) => {
            let (clock, offset) = value.split_at(at);
            let digits = offset.get(1..5).filter(|_| offset.len() == 5)?;
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let digits: i32 = digits.parse().ok()?;
            let minutes = digits / 100 * 60 + digits % 100;
            let minutes = if offset.starts_with('-') {
                -minutes
            } else {
                minutes
            };
            (clock, Some(minutes))
        }
        None => (value, None),
    };
    let time = LocalTime::from_da_tm(clock.get(..8)?, clock.get(8..)?)?;
    Some((time, offset))
}

fn date_and_time(obj: &Obj, date: Tag, time: Tag) -> Option<LocalTime> {
    LocalTime::from_da_tm(&text(obj, date)?, &text(obj, time)?)
}

struct Scopes<'a> {
    root: &'a Obj,
    /// Of the frame, then those shared by all.
    groups: [Option<&'a Obj>; 2],
}

impl<'a> Scopes<'a> {
    /// The first item of a macro.
    fn group(&self, sequence: Tag) -> Option<&'a Obj> {
        self.groups
            .into_iter()
            .flatten()
            .find_map(|g| items(g, sequence).first())
    }

    /// From a macro, else from the file.
    fn find<T>(
        &self,
        (sequence, tag): (Tag, Tag),
        classic: Option<Tag>,
        read: fn(&Obj, Tag) -> Option<T>,
    ) -> Option<T> {
        self.group(sequence)
            .and_then(|g| read(g, tag))
            .or_else(|| read(self.root, classic?))
    }
}

fn direction(obj: &Obj) -> Option<Vec3> {
    let v: Vec3 = numbers(obj, Tag(0x0018, 0x9089))?.try_into().ok()?;
    let length = dot(v, v).sqrt();
    (length > 1e-6 && length.is_finite()).then(|| v.map(|x| x / length))
}

impl AcquisitionInfo {
    /// `frame` is zero-based.
    pub(crate) fn read(root: &Obj, frame: u32) -> Self {
        let s = Scopes {
            root,
            groups: [
                items(root, FRAME_GROUPS).get(frame as usize),
                items(root, SHARED_GROUPS).first(),
            ],
        };
        let content = |tag| (FRAME_CONTENT, tag);
        let cardiac = |tag| (CARDIAC_SYNCHRONIZATION, tag);

        let date_time_tag = Tag(0x0008, 0x002A);
        let acquired = s
            .find(content(Tag(0x0018, 0x9074)), Some(date_time_tag), text)
            .and_then(|v| date_time(&v))
            .or_else(|| {
                let time = date_and_time(root, Tag(0x0008, 0x0022), Tag(0x0008, 0x0032))?;
                Some((time, None))
            });

        let image_type = FRAME_TYPES
            .into_iter()
            .filter_map(|t| s.group(t))
            .find_map(|g| text(g, Tag(0x0008, 0x9007)))
            .or_else(|| text(root, Tag(0x0008, 0x0008)));
        let contrast_tag = Tag(0x0008, 0x9209);
        let contrast = s.find((FRAME_TYPES[0], contrast_tag), Some(contrast_tag), text);

        let diffusion = s.group(MR_DIFFUSION).unwrap_or(root);
        let b_tag = Tag(0x0018, 0x9087);
        let directionality = text(diffusion, Tag(0x0018, 0x9075));
        let unweighted = || (directionality.as_deref() == Some("NONE")).then_some(0.0);
        let type_tells = image_type.as_deref().is_some_and(|t| {
            t.split('\\').any(|v| {
                matches!(
                    v.trim(),
                    "DIFFUSION" | "TRACEW" | "TRACE" | "ADC" | "FA" | "TENSOR"
                )
            })
        });
        let sequence_name = text(root, Tag(0x0018, 0x0024));

        Self {
            trigger_time_ms: s.find(
                cardiac(Tag(0x0020, 0x9153)),
                Some(Tag(0x0018, 0x1060)),
                number,
            ),
            cardiac_phase_percent: s.find(
                cardiac(Tag(0x0020, 0x9241)),
                Some(Tag(0x0020, 0x9241)),
                number,
            ),
            acquisition_time: acquired.map(|a| a.0),
            acquisition_utc_offset_min: acquired.and_then(|a| a.1),
            content_time: date_and_time(root, Tag(0x0008, 0x0023), Tag(0x0008, 0x0033)),
            series_time: date_and_time(root, Tag(0x0008, 0x0021), Tag(0x0008, 0x0031)),
            frame_reference_time_ms: number(root, Tag(0x0054, 0x1300)),
            temporal_position_identifier: whole(root, Tag(0x0020, 0x0100)),
            temporal_position_index: s.find(content(Tag(0x0020, 0x9128)), None, whole),
            acquisition_number: s.find(
                content(Tag(0x0020, 0x9156)),
                Some(Tag(0x0020, 0x0012)),
                whole,
            ),
            echo_time_ms: s.find(
                (MR_ECHO, Tag(0x0018, 0x9082)),
                Some(Tag(0x0018, 0x0081)),
                number,
            ),
            repetition_time_ms: s.find(
                (MR_TIMING, Tag(0x0018, 0x0080)),
                Some(Tag(0x0018, 0x0080)),
                number,
            ),
            echo_number: whole(root, Tag(0x0018, 0x0086)),
            b_value: number(diffusion, b_tag).or_else(unweighted),
            gradient_direction: items(diffusion, GRADIENT_DIRECTION)
                .first()
                .and_then(direction)
                .or_else(|| direction(diffusion)),
            diffusion: diffusion.get(b_tag).is_some()
                || s.group(MR_DIFFUSION).is_some()
                || contrast.as_deref() == Some("DIFFUSION")
                || type_tells
                || sequence_name.is_some_and(|n| n.contains("ep_b")),
            inversion_time_ms: s.find(
                (MR_MODIFIER, Tag(0x0018, 0x9079)),
                Some(Tag(0x0018, 0x0082)),
                number,
            ),
            flip_angle_deg: s.find(
                (MR_TIMING, Tag(0x0018, 0x1314)),
                Some(Tag(0x0018, 0x1314)),
                number,
            ),
            kvp: s.find(
                (CT_X_RAY, Tag(0x0018, 0x0060)),
                Some(Tag(0x0018, 0x0060)),
                number,
            ),
            image_type,
            convolution_kernel: s.find(
                (Tag(0x0018, 0x9314), Tag(0x0018, 0x1210)),
                Some(Tag(0x0018, 0x1210)),
                text,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_time_values() {
        let read = |v| date_time(v).map(|(t, o)| (t.seconds(), o));
        // 2001-09-09 01:46:40 is a billion seconds after 1970.
        assert_eq!(read("20010909014640"), Some((1e9, None)));
        assert_eq!(read("20010909014640.5+0530"), Some((1e9 + 0.5, Some(330))));
        assert_eq!(read("20010909014640-0330"), Some((1e9, Some(-210))));
        for bad in [
            "",
            "2001",
            "20010909",
            "20010909014640+",
            "20010909014640+05",
            "20010909014640+0é1",
            "2001090é014640",
            "20010909014640+05300",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
