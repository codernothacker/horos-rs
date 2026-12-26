//! What sets the images at one position apart.
//!
//! The rules prefer a refusal to a wrong name:
//!
//! 1. The contrast must be known. When echo, diffusion, inversion time, flip angle, kVp, image
//!    type or kernel differ at a position, the series is not one in time, whatever its clocks
//!    say. Echo alone or diffusion alone gives a [`Split`] of that kind.
//! 2. Images that are diffusion weighted, but not all with a b-value, are refused.
//! 3. Cardiac phase needs the percentage of the cycle, or trigger times that fit in one
//!    heartbeat. Trigger times over a longer span are a time since the start, as some scanners
//!    store them for dynamic series.
//! 4. Time needs the frame reference time, the acquisition time, or a temporal position. The
//!    attributes that are there must agree on the order.
//! 5. Content time and image numbers say nothing about the patient and are never used.

use std::fmt;

use viewer_types::{Vec3, dot};

use crate::acquisition::AcquisitionInfo;
use crate::phases::PhaseError;
use crate::source::FrameHeader;

/// Values closer than this are equal, in ms, s, percent, degrees and s/mm².
const SAME: f64 = 1e-4;
/// Trigger times over a longer span, in ms, are not the phases of one heartbeat.
const LONGEST_BEAT_MS: f64 = 3000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DimensionKind {
    /// Real time, or the order in time that the scanner states.
    Time,
    CardiacPhase,
    Echo,
    /// Diffusion weighting: b-value and gradient direction.
    BValue,
    /// Acquisitions that are numbered, without a known difference in time.
    Acquisition,
}

/// The one quantity in which the stacks of a series differ.
#[derive(Clone, Debug, PartialEq)]
pub struct Dimension {
    pub kind: DimensionKind,
    /// Name of the DICOM attribute with the values.
    pub attribute: &'static str,
    /// `ms`, `s`, `%`, `s/mm²`, or empty for positions and numbers that only count.
    pub unit: &'static str,
    /// One per stack, in their order. Slices of a stack may differ in time: this is the
    /// earliest, except for trigger times within a heartbeat, where it is the mean.
    /// Acquisition times count from the first one.
    pub values: Vec<f64>,
    /// One per stack for [`DimensionKind::BValue`], and empty for others.
    pub directions: Vec<Option<Vec3>>,
}

impl Dimension {
    /// Only these stacks may be called phases and played as a film.
    pub fn is_time(&self) -> bool {
        matches!(self.kind, DimensionKind::Time | DimensionKind::CardiacPhase)
    }

    /// For example `35 %`. Empty for a stack that does not exist.
    pub fn label(&self, stack: usize) -> String {
        let Some(value) = self.values.get(stack) else {
            return String::new();
        };
        let value = (value * 1000.0).round() / 1000.0;
        let mut text = match self.unit {
            "" => format!("{} {value}", self.attribute),
            unit => format!("{value} {unit}"),
        };
        if let Some(Some([x, y, z])) = self.directions.get(stack) {
            text += &format!(" ({x:.2}, {y:.2}, {z:.2})");
        }
        text
    }
}

/// `Echo Time: 10 ms, 20 ms, 30 ms`
impl fmt::Display for Dimension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const SHOWN: usize = 6;
        let mut labels: Vec<String> = (0..self.values.len().min(SHOWN))
            .map(|i| self.label(i))
            .collect();
        if self.values.len() > SHOWN {
            labels.push(format!("... ({} in all)", self.values.len()));
        }
        write!(f, "{}: {}", self.attribute, labels.join(", "))
    }
}

/// A series divided into stacks.
#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    pub dimension: Dimension,
    /// Frames of each stack, in the order of the values.
    pub stacks: Vec<Vec<usize>>,
}

/// An attribute with one number.
struct Attribute {
    name: &'static str,
    unit: &'static str,
    get: fn(&AcquisitionInfo) -> Option<f64>,
}

const PERCENT: Attribute = Attribute {
    name: "Nominal Percentage of Cardiac Phase",
    unit: "%",
    get: |a| a.cardiac_phase_percent,
};
const TRIGGER: Attribute = Attribute {
    name: "Trigger Time",
    unit: "ms",
    get: |a| a.trigger_time_ms,
};
const FRAME_REFERENCE: Attribute = Attribute {
    name: "Frame Reference Time",
    unit: "ms",
    get: |a| a.frame_reference_time_ms,
};
const ACQUISITION_TIME: Attribute = Attribute {
    name: "Acquisition Time",
    unit: "s",
    get: |a| a.acquisition_time.map(|t| t.seconds()),
};
const TEMPORAL_IDENTIFIER: Attribute = Attribute {
    name: "Temporal Position Identifier",
    unit: "",
    get: |a| a.temporal_position_identifier.map(|v| v as f64),
};
const TEMPORAL_INDEX: Attribute = Attribute {
    name: "Temporal Position Index",
    unit: "",
    get: |a| a.temporal_position_index.map(|v| v as f64),
};
const ACQUISITION_NUMBER: Attribute = Attribute {
    name: "Acquisition Number",
    unit: "",
    get: |a| a.acquisition_number.map(|v| v as f64),
};
const ECHO_TIME: Attribute = Attribute {
    name: "Echo Time",
    unit: "ms",
    get: |a| a.echo_time_ms,
};
const ECHO_NUMBER: Attribute = Attribute {
    name: "Echo Number",
    unit: "",
    get: |a| a.echo_number.map(|v| v as f64),
};
const B_VALUE: Attribute = Attribute {
    name: "Diffusion b-value",
    unit: "s/mm²",
    get: |a| a.b_value,
};
const OTHER_NUMBERS: [Attribute; 3] = [
    Attribute {
        name: "Inversion Time",
        unit: "ms",
        get: |a| a.inversion_time_ms,
    },
    Attribute {
        name: "Flip Angle",
        unit: "°",
        get: |a| a.flip_angle_deg,
    },
    Attribute {
        name: "KVP",
        unit: "kV",
        get: |a| a.kvp,
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    /// The same for all images at each position, or absent.
    None,
    /// Known, and different for all images at each position.
    Separates,
    /// Anything else: repeated values, or images without one.
    Partly,
}

struct Positions<'a> {
    headers: &'a [&'a FrameHeader],
    /// Frames at each position, from the first slice to the last. All of one length.
    frames: Vec<Vec<usize>>,
}

fn same(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() <= SAME,
        (a, b) => a.is_none() && b.is_none(),
    }
}

fn same_direction(a: Option<Vec3>, b: Option<Vec3>) -> bool {
    match (a, b) {
        // About 0.8 degrees.
        (Some(a), Some(b)) => dot(a, b) > 0.9999,
        (a, b) => a.is_none() && b.is_none(),
    }
}

impl Positions<'_> {
    fn info(&self, frame: usize) -> &AcquisitionInfo {
        &self.headers[frame].acquisition
    }

    /// `equal` compares two images, `known` tells whether one has a value.
    fn change_by(
        &self,
        equal: impl Fn(&AcquisitionInfo, &AcquisitionInfo) -> bool,
        known: impl Fn(&AcquisitionInfo) -> bool,
    ) -> Change {
        let (mut constant, mut separates) = (true, true);
        for frames in &self.frames {
            for (i, a) in frames.iter().enumerate() {
                separates &= known(self.info(*a));
                // Series with very many repetitions are rare, and this stops early.
                for b in &frames[i + 1..] {
                    if equal(self.info(*a), self.info(*b)) {
                        separates = false;
                    } else {
                        constant = false;
                    }
                    if !constant && !separates {
                        return Change::Partly;
                    }
                }
            }
        }
        match (constant, separates) {
            (true, _) => Change::None,
            (false, true) => Change::Separates,
            (false, false) => Change::Partly,
        }
    }

    fn change(&self, a: &Attribute) -> Change {
        self.change_by(
            |x, y| same((a.get)(x), (a.get)(y)),
            |x| (a.get)(x).is_some(),
        )
    }

    fn sort(&mut self, a: &Attribute) {
        let headers = self.headers;
        let value = |f: &usize| (a.get)(&headers[*f].acquisition).unwrap_or(f64::INFINITY);
        for frames in &mut self.frames {
            frames.sort_by(|x, y| value(x).total_cmp(&value(y)));
        }
    }

    /// Values of one stack, slice by slice. Only for attributes that separate.
    fn values(&self, a: &Attribute, stack: usize) -> impl Iterator<Item = f64> {
        self.frames
            .iter()
            .filter_map(move |f| (a.get)(self.info(f[stack])))
    }

    fn stacks(&self) -> usize {
        self.frames.first().map_or(0, Vec::len)
    }

    /// All slices of a stack have the same value. The positions must be sorted.
    fn equal_in_stacks(&self, a: &Attribute) -> bool {
        (0..self.stacks()).all(|k| {
            let mut values = self.values(a, k);
            let first = values.next();
            values.all(|v| same(Some(v), first))
        })
    }

    /// The value never goes down from one stack to the next, where it is known.
    fn agrees(&self, a: &Attribute) -> bool {
        self.frames.iter().all(|frames| {
            frames.windows(2).all(
                |p| match ((a.get)(self.info(p[0])), (a.get)(self.info(p[1]))) {
                    (Some(x), Some(y)) => y >= x - SAME,
                    _ => true,
                },
            )
        })
    }

    /// Each stack ends before the next one starts.
    fn one_after_another(&self, a: &Attribute) -> bool {
        (1..self.stacks()).all(|k| {
            let before = self.values(a, k - 1).fold(f64::NEG_INFINITY, f64::max);
            before < self.values(a, k).fold(f64::INFINITY, f64::min)
        })
    }

    fn dimension(&self, kind: DimensionKind, a: &Attribute) -> Dimension {
        let value = |k| self.values(a, k).fold(f64::INFINITY, f64::min);
        Dimension {
            kind,
            attribute: a.name,
            unit: a.unit,
            values: (0..self.stacks()).map(value).collect(),
            directions: Vec::new(),
        }
    }
}

/// Finds the dimension, and sorts the frames at each position by it. `positions` holds the
/// same number of frames, at least two, at each, from the first slice to the last. For series
/// whose positions are known already; [`crate::split_repeated`] finds them.
pub fn split_positions(
    headers: &[&FrameHeader],
    positions: Vec<Vec<usize>>,
) -> Result<Split, PhaseError> {
    let mut p = Positions {
        headers,
        frames: positions,
    };
    let dimension = find(&mut p)?;
    let stack = |k: usize| p.frames.iter().map(|f| f[k]).collect();
    Ok(Split {
        dimension,
        stacks: (0..p.stacks()).map(stack).collect(),
    })
}

fn find(p: &mut Positions) -> Result<Dimension, PhaseError> {
    let varies = |p: &Positions, a: &Attribute| p.change(a) != Change::None;
    let (echo_time, echo_number) = (p.change(&ECHO_TIME), p.change(&ECHO_NUMBER));
    let b_value = p.change(&B_VALUE);
    let direction = p.change_by(
        |x, y| same_direction(x.gradient_direction, y.gradient_direction),
        |_| true,
    );
    let mut varying: Vec<&'static str> = Vec::new();
    let mut note = |changes: bool, name| {
        if changes {
            varying.push(name);
        }
    };
    note(echo_time != Change::None, ECHO_TIME.name);
    note(echo_number != Change::None, ECHO_NUMBER.name);
    let echoes = echo_time != Change::None || echo_number != Change::None;
    note(b_value != Change::None, B_VALUE.name);
    note(direction != Change::None, "Diffusion Gradient Orientation");
    let diffusion = b_value != Change::None || direction != Change::None;
    let mut others = false;
    for a in &OTHER_NUMBERS {
        let changes = varies(p, a);
        note(changes, a.name);
        others |= changes;
    }
    let types = p.change_by(|x, y| x.image_type == y.image_type, |_| true) != Change::None;
    note(types, "Image Type");
    let kernels = p.change_by(
        |x, y| x.convolution_kernel == y.convolution_kernel,
        |_| true,
    ) != Change::None;
    note(kernels, "Convolution Kernel");
    others |= types || kernels;
    let positions_in_time = [&PERCENT, &TEMPORAL_IDENTIFIER, &TEMPORAL_INDEX];
    let mut stated_time = false;
    for a in positions_in_time {
        let changes = varies(p, a);
        note(changes, a.name);
        stated_time |= changes;
    }

    let mut infos = p.frames.iter().flatten().map(|f| p.info(*f));
    if infos.any(|a| a.diffusion)
        && !p
            .frames
            .iter()
            .flatten()
            .all(|f| p.info(*f).b_value.is_some())
    {
        return Err(PhaseError::DiffusionWithoutBValues);
    }
    if echoes || diffusion || others {
        let mixed = Err(PhaseError::Mixed { varying });
        if others || stated_time || echoes && diffusion {
            return mixed;
        }
        if diffusion {
            return diffusion_weightings(p).map_or(mixed, Ok);
        }
        let by = if echo_time == Change::Separates {
            &ECHO_TIME
        } else if echo_time == Change::None && echo_number == Change::Separates {
            &ECHO_NUMBER
        } else {
            return mixed;
        };
        p.sort(by);
        if !p.equal_in_stacks(by) {
            return mixed;
        }
        return Ok(p.dimension(DimensionKind::Echo, by));
    }

    if let Some(phase) = cardiac(p, &varying)? {
        return Ok(phase);
    }
    if let Some(time) = time(p, &varying)? {
        return Ok(time);
    }
    if p.change(&ACQUISITION_NUMBER) == Change::Separates {
        p.sort(&ACQUISITION_NUMBER);
        if p.equal_in_stacks(&ACQUISITION_NUMBER) {
            return Ok(p.dimension(DimensionKind::Acquisition, &ACQUISITION_NUMBER));
        }
    }
    for a in [&ACQUISITION_TIME, &ACQUISITION_NUMBER] {
        if varies(p, a) {
            varying.push(a.name);
        }
    }
    if varying.is_empty() {
        Err(PhaseError::Unknown)
    } else {
        Err(PhaseError::Mixed { varying })
    }
}

/// `None` when b-value and direction together do not tell all images at a position apart, as
/// with repeated averages.
fn diffusion_weightings(p: &mut Positions) -> Option<Dimension> {
    let headers = p.headers;
    let key = |f: usize| {
        let a = &headers[f].acquisition;
        (a.b_value, a.gradient_direction)
    };
    let equal = |a: usize, b: usize| {
        let ((b1, d1), (b2, d2)) = (key(a), key(b));
        same(b1, b2) && same_direction(d1, d2)
    };
    // By b-value, and equal ones in the order of the first position.
    p.sort(&B_VALUE);
    let first = p.frames.first()?.clone();
    for frames in &mut p.frames {
        let sorted: Vec<usize> = first
            .iter()
            .filter_map(|f| {
                let mut found = frames.iter().copied().filter(|g| equal(*f, *g));
                // Exactly one.
                found.next().filter(|_| found.next().is_none())
            })
            .collect();
        if sorted.len() != first.len() {
            return None;
        }
        *frames = sorted;
    }
    Some(Dimension {
        directions: first.iter().map(|f| key(*f).1).collect(),
        ..p.dimension(DimensionKind::BValue, &B_VALUE)
    })
}

fn contradiction(a: &Attribute, b: &Attribute) -> PhaseError {
    PhaseError::Contradiction {
        attributes: [a.name, b.name],
    }
}

/// `Ok(None)` when the series is not divided by cardiac phase.
fn cardiac(p: &mut Positions, varying: &[&'static str]) -> Result<Option<Dimension>, PhaseError> {
    let mixed = |extra: Option<&'static str>| {
        let varying = varying.iter().copied().chain(extra).collect();
        Err(PhaseError::Mixed { varying })
    };
    let trigger = p.change(&TRIGGER);
    match p.change(&PERCENT) {
        Change::Separates => {
            p.sort(&PERCENT);
            if !p.equal_in_stacks(&PERCENT) {
                return mixed(None);
            }
            if !p.agrees(&TRIGGER) {
                return Err(contradiction(&PERCENT, &TRIGGER));
            }
            return Ok(Some(p.dimension(DimensionKind::CardiacPhase, &PERCENT)));
        }
        Change::Partly => return mixed(None),
        Change::None => {}
    }
    match trigger {
        Change::None => return Ok(None),
        Change::Partly => return mixed(Some(TRIGGER.name)),
        Change::Separates => {}
    }
    p.sort(&TRIGGER);
    let last = p.stacks() - 1;
    let longest = p
        .values(&TRIGGER, last)
        .zip(p.values(&TRIGGER, 0))
        .map(|(b, a)| b - a)
        .fold(0.0, f64::max);
    if longest > LONGEST_BEAT_MS {
        return Ok(None);
    }
    for a in [&TEMPORAL_IDENTIFIER, &TEMPORAL_INDEX] {
        if !p.agrees(a) {
            return Err(contradiction(&TRIGGER, a));
        }
    }
    let mut phase = p.dimension(DimensionKind::CardiacPhase, &TRIGGER);
    let slices = p.frames.len() as f64;
    phase.values = (0..=last)
        .map(|k| p.values(&TRIGGER, k).sum::<f64>() / slices)
        .collect();
    Ok(Some(phase))
}

/// `Ok(None)` when no attribute states a time or an order in time.
fn time(p: &mut Positions, varying: &[&'static str]) -> Result<Option<Dimension>, PhaseError> {
    let clocks = [&FRAME_REFERENCE, &ACQUISITION_TIME, &TRIGGER];
    let counters = [&TEMPORAL_IDENTIFIER, &TEMPORAL_INDEX];
    // Repeated values of the ones that count from the start mean a second dimension. The
    // clock of an acquisition may well stand still for a while.
    for a in [&FRAME_REFERENCE, &TEMPORAL_IDENTIFIER, &TEMPORAL_INDEX] {
        if p.change(a) == Change::Partly {
            let mut varying = varying.to_vec();
            if !varying.contains(&a.name) {
                varying.push(a.name);
            }
            return Err(PhaseError::Mixed { varying });
        }
    }
    let offset = |f: &usize| p.info(*f).acquisition_utc_offset_min;
    let mut offsets = p.frames.iter().flatten().map(offset);
    let first = offsets.next();
    let one_clock = offsets.all(|o| Some(o) == first);
    let usable = |a: &Attribute| one_clock || a.name != ACQUISITION_TIME.name;

    let all: Vec<&Attribute> = clocks
        .into_iter()
        .chain(counters)
        .filter(|a| usable(a) && p.change(a) != Change::None)
        .collect();
    let mut overlap = None;
    for a in &all {
        if p.change(a) != Change::Separates {
            continue;
        }
        p.sort(a);
        if let Some(b) = all.iter().find(|b| !p.agrees(b)) {
            return Err(contradiction(a, b));
        }
        if a.unit.is_empty() {
            if !p.equal_in_stacks(a) {
                let varying = varying.to_vec();
                return Err(PhaseError::Mixed { varying });
            }
        } else if !p.one_after_another(a) {
            // Slice after slice, each through all times. A counter may still tell which
            // images the scanner puts together.
            overlap = Some(a.name);
            continue;
        }
        let mut dimension = p.dimension(DimensionKind::Time, a);
        if a.name == ACQUISITION_TIME.name {
            let start = dimension.values[0];
            dimension.values.iter_mut().for_each(|v| *v -= start);
        }
        return Ok(Some(dimension));
    }
    match overlap {
        Some(attribute) => Err(PhaseError::Overlap { attribute }),
        None => Ok(None),
    }
}
