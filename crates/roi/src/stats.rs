use crate::{Shape, fill};
use viewer_types::{Frame, Pixels};

/// Statistics of the pixels inside an ROI, all exact for the pixels used.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    /// Pixels used. Pixels with a NaN or infinite value are not used.
    pub count: usize,
    pub mean: f64,
    /// Sample standard deviation (divisor `count - 1`, as Horos). `None` for one pixel.
    pub sd: Option<f64>,
    pub min: f64,
    pub max: f64,
    pub sum: f64,
    /// Middle value; the mean of the two middle values for an even count.
    pub median: f64,
    /// `m3 / m2^1.5` with `mk` the mean of the k-th power of the distance from the
    /// mean (divisor `count`). Positive: long tail to high values. `None` if all
    /// values are equal. Horos divides by `count - 1` in every `mk`, so its value is
    /// smaller by the factor `sqrt((count - 1) / count)`.
    pub skewness: Option<f64>,
    /// Excess kurtosis `m4 / m2^2 - 3`, zero for a normal distribution. `None` if all
    /// values are equal. With `k` for this value, Horos gives
    /// `(k + 3) (count - 1) / count - 3`, for the same reason.
    pub kurtosis: Option<f64>,
}

/// Which value of a pixel to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    /// The value of a grey pixel, or the mean of R, G and B.
    #[default]
    Value,
    /// Only for colour frames.
    Red,
    Green,
    Blue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatsError {
    /// Length, angle, Cobb, axis, perpendiculars, arrow, text and layer have no pixels.
    NoArea,
    /// Only a length and an open polygon have a profile.
    NoLine,
    /// No usable pixel: outside the frame, or smaller than a pixel.
    NoPixels,
    /// The pixel buffer does not match the frame size.
    BadFrame,
    /// Red, green or blue of a grey frame.
    NoChannel,
    /// Bin count or range of a histogram.
    BadHistogram,
}

impl std::fmt::Display for StatsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            StatsError::NoLine => "this kind of ROI is no line",
            StatsError::NoArea => "this kind of ROI has no area",
            StatsError::NoPixels => "no pixel centre lies inside the ROI",
            StatsError::BadFrame => "pixel buffer does not match the frame size",
            StatsError::NoChannel => "a grey image has no colour channels",
            StatsError::BadHistogram => "the histogram needs 1 to 65536 bins and a valid range",
        })
    }
}

impl std::error::Error for StatsError {}

/// The finite values of a frame under a shape. Every use walks over the pixels again
/// instead of storing them.
pub(crate) struct Values<'a> {
    shape: &'a Shape,
    frame: &'a Frame,
    channel: Channel,
    /// Values are given times this, to have them exactly in `f32`.
    pub scale: f64,
}

impl<'a> Values<'a> {
    pub fn new(shape: &'a Shape, frame: &'a Frame, channel: Channel) -> Result<Self, StatsError> {
        let len = (frame.width as usize).checked_mul(frame.height as usize);
        let have = match &frame.pixels {
            Pixels::Gray(p) => Some(p.len()),
            Pixels::Rgba8(p) => (p.len() % 4 == 0).then_some(p.len() / 4),
        };
        if len.is_none() || len != have {
            return Err(StatsError::BadFrame);
        }
        let scale = match (&frame.pixels, channel) {
            (Pixels::Gray(_), Channel::Value) => 1.0,
            (Pixels::Gray(_), _) => return Err(StatsError::NoChannel),
            (Pixels::Rgba8(_), Channel::Value) => 3.0,
            (Pixels::Rgba8(_), _) => 1.0,
        };
        Ok(Values {
            shape,
            frame,
            channel,
            scale,
        })
    }

    /// Of the pixel at this index, times `scale`.
    pub fn at(&self, i: usize) -> f32 {
        match &self.frame.pixels {
            Pixels::Gray(p) => p[i],
            Pixels::Rgba8(p) => {
                let [r, g, b] = [p[4 * i], p[4 * i + 1], p[4 * i + 2]].map(f32::from);
                match self.channel {
                    Channel::Value => r + g + b,
                    Channel::Red => r,
                    Channel::Green => g,
                    Channel::Blue => b,
                }
            }
        }
    }

    /// `false` for shapes without area.
    fn for_each(&self, mut f: impl FnMut(f32)) -> bool {
        let width = self.frame.width as usize;
        fill::for_each_run(
            self.shape,
            self.frame.width,
            self.frame.height,
            |row, cols| {
                let start = row as usize * width;
                cols.map(|c| self.at(start + c as usize))
                    .filter(|v| v.is_finite())
                    .for_each(&mut f);
            },
        )
    }

    /// The values at two ranks (0 is the smallest), found with fixed memory: count by
    /// the upper half of a sortable key, then by the lower half within one bucket.
    fn at_ranks(&self, ranks: [u64; 2]) -> [f32; 2] {
        // Flips the bits so that the order of the keys is the order of the values.
        let key = |v: f32| {
            let bits = v.to_bits();
            bits ^ if bits >> 31 == 1 { u32::MAX } else { 1 << 31 }
        };
        let value =
            |key: u32| f32::from_bits(key ^ if key >> 31 == 1 { 1 << 31 } else { u32::MAX });
        // Bucket that holds a rank, and the rank inside it.
        let find = |counts: &[u64], mut rank: u64| {
            for (i, &n) in counts.iter().enumerate() {
                if rank < n {
                    return (i as u32, rank);
                }
                rank -= n;
            }
            (0, 0)
        };
        let mut counts = vec![0u64; 1 << 16];
        self.for_each(|v| counts[(key(v) >> 16) as usize] += 1);
        let found = ranks.map(|r| find(&counts, r));
        let mut lower = |bucket: u32| {
            counts.fill(0);
            self.for_each(|v| {
                if key(v) >> 16 == bucket {
                    counts[(key(v) & 0xFFFF) as usize] += 1;
                }
            });
            counts.clone()
        };
        let first = lower(found[0].0);
        let second = (found[1].0 != found[0].0).then(|| lower(found[1].0));
        let pick =
            |(bucket, rank): (u32, u64), counts: &[u64]| value(bucket << 16 | find(counts, rank).0);
        [
            pick(found[0], &first),
            pick(found[1], second.as_ref().unwrap_or(&first)),
        ]
    }
}

/// Statistics over the pixels chosen by the crate's inclusion rule. For colour frames
/// ask for each [`Channel`]. Memory use does not depend on the size of the image.
///
/// For brush ROIs on colour images Horos computes `alpha + red + green / 3`
/// (`getROIValue`, `DCMPix.m`), and the mean of R, G and B for the other kinds.
pub fn statistics(shape: &Shape, frame: &Frame, channel: Channel) -> Result<Stats, StatsError> {
    let values = Values::new(shape, frame, channel)?;
    // Mean and central power sums, updated per value: stable, and one pass.
    let (mut n, mut mean, mut sum) = (0u64, 0.0, 0.0);
    let (mut s2, mut s3, mut s4) = (0.0, 0.0, 0.0);
    let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
    let has_area = values.for_each(|v| {
        (min, max) = (min.min(v), max.max(v));
        let v = f64::from(v);
        sum += v;
        let before = n as f64;
        n += 1;
        let count = n as f64;
        let d = v - mean;
        let step = d / count;
        let square = d * step * before;
        mean += step;
        s4 += square * step * step * (count * count - 3.0 * count + 3.0) + 6.0 * step * step * s2
            - 4.0 * step * s3;
        s3 += square * step * (count - 2.0) - 3.0 * step * s2;
        s2 += square;
    });
    match (has_area, n) {
        (false, _) => return Err(StatsError::NoArea),
        (true, 0) => return Err(StatsError::NoPixels),
        _ => {}
    }
    let [low, high] = values.at_ranks([(n - 1) / 2, n / 2]).map(f64::from);
    let count = n as f64;
    let varies = min < max;
    Ok(Stats {
        count: n as usize,
        mean: mean / values.scale,
        sd: (n > 1).then(|| (s2 / (count - 1.0)).sqrt() / values.scale),
        min: f64::from(min) / values.scale,
        max: f64::from(max) / values.scale,
        sum: sum / values.scale,
        median: (low + high) / 2.0 / values.scale,
        skewness: varies.then(|| count.sqrt() * s3 / s2.powf(1.5)),
        kurtosis: varies.then(|| count * s4 / (s2 * s2) - 3.0),
    })
}

/// The values themselves, row after row, of the same pixels as [`statistics`]. Empty for shapes
/// without area.
pub fn pixel_values(
    shape: &Shape,
    frame: &Frame,
    channel: Channel,
) -> Result<Vec<f32>, StatsError> {
    let values = Values::new(shape, frame, channel)?;
    let mut all = Vec::new();
    values.for_each(|v| all.push((f64::from(v) / values.scale) as f32));
    Ok(all)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HistogramSpec {
    /// 1 to 65536.
    pub bins: usize,
    /// First and last edge. `None`: the smallest and largest value under the ROI.
    pub range: Option<[f64; 2]>,
}

/// Bin `i` counts the values from `first + i * width` up to, but not including, the
/// next edge. The last bin includes its upper edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    pub first: f64,
    /// Zero if the range is a single value, which is then all in the first bin.
    pub width: f64,
    pub counts: Vec<u64>,
    /// Values outside the range.
    pub below: u64,
    pub above: u64,
}

/// Histogram of the same pixels as [`statistics`].
pub fn histogram(
    shape: &Shape,
    frame: &Frame,
    channel: Channel,
    spec: HistogramSpec,
) -> Result<Histogram, StatsError> {
    if !(1..=1 << 16).contains(&spec.bins) {
        return Err(StatsError::BadHistogram);
    }
    let values = Values::new(shape, frame, channel)?;
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    if !values.for_each(|v| (min, max) = (min.min(v.into()), max.max(v.into()))) {
        return Err(StatsError::NoArea);
    }
    if min > max {
        return Err(StatsError::NoPixels);
    }
    let [first, last] = spec
        .range
        .unwrap_or([min / values.scale, max / values.scale]);
    let width = (last - first) / spec.bins as f64;
    if !(first <= last && width.is_finite()) {
        return Err(StatsError::BadHistogram);
    }
    let mut out = Histogram {
        first,
        width,
        counts: vec![0; spec.bins],
        below: 0,
        above: 0,
    };
    values.for_each(|v| {
        let v = f64::from(v) / values.scale;
        if v < first {
            out.below += 1;
        } else if v > last {
            out.above += 1;
        } else {
            // 0 / 0 gives bin 0.
            let bin = ((v - first) / width) as usize;
            out.counts[bin.min(spec.bins - 1)] += 1;
        }
    });
    Ok(out)
}
