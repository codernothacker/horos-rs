//! NIfTI-1 and NIfTI-2 volumes, in one file or two, also compressed with gzip.
//!
//! The format counts to the right, the front and the head of the patient, DICOM to the left,
//! the back and the head. The images of a file mostly stand on their heads, so rows and columns
//! are turned round where that brings them into the usual view; the position goes with them,
//! and no value changes. Slices stay as they are cut.
//!
//! <https://nifti.nimh.nih.gov/pub/dist/src/niftilib/nifti1.h>

use flate2::read::MultiGzDecoder;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::{Error, MAX_IMAGES, MAX_VOLUME, Picture, Result, ValueKind, go_on, picture, sizes};

type Vec3 = [f64; 3];

const HEADER_1: usize = 348;
const HEADER_2: usize = 540;
/// Cosine between rows and columns: a pixel at the far edge of 500 mm moves by 0.25 mm.
const STRAIGHT: f64 = 5e-4;
/// Millimetres of a voxel.
const LENGTHS: std::ops::RangeInclusive<f64> = 1e-6..=1e4;
/// No image is farther away.
const FAR: f64 = 1e6;

/// Which of the two positions that a file can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceFrom {
    /// A turn and a shift, mostly those of the scanner.
    Qform,
    /// Any three axes, often those of an atlas.
    Sform,
    /// The file says nothing. Its axes are taken for right, front and head, as the first
    /// version of the format did, and what is made of it says that this is a guess.
    Nothing,
}

/// What the file says that a position is about.
fn meaning(code: i64) -> &'static str {
    match code {
        1 => "the scanner",
        2 => "another scan",
        3 => "the Talairach atlas",
        4 => "the MNI 152 atlas",
        5 => "another atlas",
        _ => "a space that is not known here",
    }
}

/// Places of the images as DICOM has them, mm to the left, back and head.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Centre of the first pixel of the first image.
    pub origin: Vec3,
    /// Along a row, and down a column.
    pub axes: [Vec3; 2],
    /// From pixel to pixel along a row, and down a column.
    pub spacing: [f64; 2],
    /// From image to image. Need not stand upright on them.
    pub step: Vec3,
    /// The length of `step` is that of the file, and not made up for a single image.
    known: bool,
    /// Rows, and columns, run against those of the file.
    pub turned: [bool; 2],
}

impl Grid {
    pub fn normal(&self) -> Vec3 {
        cross(self.axes[0], self.axes[1])
    }

    /// Upright from image to image, mm. `None` for a single image without a thickness.
    pub fn distance(&self) -> Option<f64> {
        self.known.then(|| dot(self.step, self.normal()).abs())
    }

    pub fn position(&self, slice: u32) -> Vec3 {
        std::array::from_fn(|i| self.origin[i] + self.step[i] * f64::from(slice))
    }

    /// Letters at the left, right, upper and lower edge.
    pub fn letters(&self) -> [char; 4] {
        let main = |v: Vec3| {
            let i = main_axis(v);
            let ways = [['R', 'L'], ['A', 'P'], ['F', 'H']][i];
            if v[i] < 0.0 { [ways[1], ways[0]] } else { ways }
        };
        let [[left, right], [top, bottom]] = self.axes.map(main);
        [left, right, top, bottom]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub from: PlaceFrom,
    /// What it is about.
    pub about: &'static str,
    /// Or why it cannot be used.
    pub grid: Result<Grid, &'static str>,
}

/// The value is `slope * stored + intercept`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub slope: f64,
    pub intercept: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Metre,
    Millimetre,
    Micrometre,
    /// Taken for millimetres.
    Unknown,
}

/// How a value is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stored {
    Plain(ValueKind),
    /// Become floating point numbers with 64 bits when all of them fit.
    I64,
    U64,
    /// Red, green, blue and how much is seen of the pixel.
    Rgba,
}

impl Stored {
    fn of(datatype: i64) -> Result<Self> {
        Ok(match datatype {
            2 => Self::Plain(ValueKind::U8),
            4 => Self::Plain(ValueKind::I16),
            8 => Self::Plain(ValueKind::I32),
            16 => Self::Plain(ValueKind::F32),
            64 => Self::Plain(ValueKind::F64),
            128 => Self::Plain(ValueKind::Rgb8),
            256 => Self::Plain(ValueKind::I8),
            512 => Self::Plain(ValueKind::U16),
            768 => Self::Plain(ValueKind::U32),
            1024 => Self::I64,
            1280 => Self::U64,
            2304 => Self::Rgba,
            1 => return Err(Error::Unsupported("values of one bit")),
            32 | 1792 | 2048 => return Err(Error::Unsupported("complex numbers")),
            1536 => {
                let what = "floating point numbers with 128 bits";
                return Err(Error::Unsupported(what));
            }
            _ => return Err(Error::Damaged),
        })
    }

    /// Bytes of a pixel, and of a number in it.
    fn sizes(self) -> [usize; 2] {
        match self {
            Self::Plain(kind) => {
                let [sample, samples] = sizes(kind);
                [sample * samples, sample]
            }
            Self::I64 | Self::U64 => [8, 8],
            Self::Rgba => [4, 1],
        }
    }

    fn kind(self) -> ValueKind {
        match self {
            Self::Plain(kind) => kind,
            Self::I64 | Self::U64 => ValueKind::F64,
            Self::Rgba => ValueKind::Rgb8,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Nifti {
    pub width: u32,
    pub height: u32,
    pub slices: u32,
    /// Volumes one after the other.
    pub times: u32,
    /// From volume to volume, ms, when the file says it.
    pub interval: Option<f64>,
    pub scale: Option<Scale>,
    /// Least and greatest value to be shown, when the file says it.
    pub shown: Option<[f64; 2]>,
    pub unit: Unit,
    /// Those that the file has, the one of the scanner first. Never empty.
    pub places: Vec<Placed>,
    stored: Stored,
    big_endian: bool,
    /// The file with the values, which may be the same one.
    values: PathBuf,
    packed: bool,
    offset: u64,
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(v: Vec3) -> f64 {
    dot(v, v).sqrt()
}

fn main_axis(v: Vec3) -> usize {
    let size = v.map(f64::abs);
    match () {
        _ if size[0] >= size[1] && size[0] >= size[2] => 0,
        _ if size[1] >= size[2] => 1,
        _ => 2,
    }
}

/// The numbers of a header. The callers ask only for places within it.
struct Header {
    bytes: Vec<u8>,
    big: bool,
}

impl Header {
    fn get<const N: usize>(&self, at: usize) -> [u8; N] {
        let mut out = [0; N];
        if let Some(from) = self.bytes.get(at..at + N) {
            out.copy_from_slice(from);
        }
        if self.big {
            out.reverse();
        }
        out
    }

    fn i16(&self, at: usize) -> i64 {
        i16::from_le_bytes(self.get(at)).into()
    }

    fn i32(&self, at: usize) -> i64 {
        i32::from_le_bytes(self.get(at)).into()
    }

    fn i64(&self, at: usize) -> i64 {
        i64::from_le_bytes(self.get(at))
    }

    fn f32(&self, at: usize) -> f64 {
        f32::from_le_bytes(self.get(at)).into()
    }

    fn f64(&self, at: usize) -> f64 {
        f64::from_le_bytes(self.get(at))
    }
}

/// Both versions with the same names.
struct Fields {
    dim: [i64; 8],
    datatype: i64,
    bitpix: i64,
    pixdim: [f64; 8],
    offset: f64,
    slope: f64,
    intercept: f64,
    shown: [f64; 2],
    units: i64,
    qform: i64,
    sform: i64,
    quatern: Vec3,
    shift: Vec3,
    rows: [[f64; 4]; 3],
    /// Header and values are one file.
    single: bool,
    /// Where the values begin at the earliest.
    least: u64,
}

impl Fields {
    fn read(h: &Header, second: bool) -> Result<Self> {
        use std::array::from_fn;
        let magic = |at: usize| h.bytes.get(at..at + 4).unwrap_or_default();
        Ok(match second {
            false => Self {
                single: match magic(344) {
                    b"n+1\0" => true,
                    b"ni1\0" => false,
                    _ => return Err(Error::Analyze),
                },
                dim: from_fn(|i| h.i16(40 + 2 * i)),
                datatype: h.i16(70),
                bitpix: h.i16(72),
                pixdim: from_fn(|i| h.f32(76 + 4 * i)),
                offset: h.f32(108),
                slope: h.f32(112),
                intercept: h.f32(116),
                shown: [h.f32(128), h.f32(124)],
                units: h.bytes.get(123).copied().unwrap_or(0).into(),
                qform: h.i16(252),
                sform: h.i16(254),
                quatern: from_fn(|i| h.f32(256 + 4 * i)),
                shift: from_fn(|i| h.f32(268 + 4 * i)),
                rows: from_fn(|r| from_fn(|c| h.f32(280 + 16 * r + 4 * c))),
                least: 352,
            },
            true => Self {
                single: match magic(4) {
                    b"n+2\0" => true,
                    b"ni2\0" => false,
                    _ => return Err(Error::Damaged),
                },
                dim: from_fn(|i| h.i64(16 + 8 * i)),
                datatype: h.i16(12),
                bitpix: h.i16(14),
                pixdim: from_fn(|i| h.f64(104 + 8 * i)),
                // More than 2^53 is refused in any case.
                offset: h.i64(168) as f64,
                slope: h.f64(176),
                intercept: h.f64(184),
                shown: [h.f64(200), h.f64(192)],
                units: h.i32(500),
                qform: h.i32(344),
                sform: h.i32(348),
                quatern: from_fn(|i| h.f64(352 + 8 * i)),
                shift: from_fn(|i| h.f64(376 + 8 * i)),
                rows: from_fn(|r| from_fn(|c| h.f64(400 + 32 * r + 8 * c))),
                least: 544,
            },
        })
    }

    /// Method 2 of `nifti1.h`: columns of the matrix, and the shift.
    fn by_quaternion(&self) -> [Vec3; 4] {
        let [mut b, mut c, mut d] = self.quatern;
        let mut a = 1.0 - (b * b + c * c + d * d);
        if a < 1e-7 {
            // A turn by 180 degrees.
            let long = 1.0 / (b * b + c * c + d * d).sqrt();
            (b, c, d) = (b * long, c * long, d * long);
            a = 0.0;
        } else {
            a = a.sqrt();
        }
        let [x, y, z] = [1, 2, 3].map(|i| self.pixdim[i].abs());
        let z = if self.pixdim[0] < 0.0 { -z } else { z };
        [
            [
                a * a + b * b - c * c - d * d,
                2.0 * (b * c + a * d),
                2.0 * (b * d - a * c),
            ]
            .map(|v| v * x),
            [
                2.0 * (b * c - a * d),
                a * a + c * c - b * b - d * d,
                2.0 * (c * d + a * b),
            ]
            .map(|v| v * y),
            [
                2.0 * (b * d + a * c),
                2.0 * (c * d - a * b),
                a * a + d * d - b * b - c * c,
            ]
            .map(|v| v * z),
            self.shift,
        ]
    }

    fn by_rows(&self) -> [Vec3; 4] {
        std::array::from_fn(|c| std::array::from_fn(|r| self.rows[r][c]))
    }

    fn by_size(&self) -> [Vec3; 4] {
        let [x, y, z] = [1, 2, 3].map(|i| self.pixdim[i].abs());
        [[x, 0.0, 0.0], [0.0, y, 0.0], [0.0, 0.0, z], [0.0; 3]]
    }
}

/// `to` are the ways from voxel to voxel in the file and the place of the first one, in its
/// own unit, to the right, front and head.
fn grid(to: [Vec3; 4], unit: f64, [width, height, slices]: [u32; 3]) -> Result<Grid, &'static str> {
    let [mut x, mut y, mut z, mut origin] =
        to.map(|v| [-v[0] * unit, -v[1] * unit, v[2] * unit].map(|v| v + 0.0));
    if [x, y, z, origin].concat().iter().any(|v| !v.is_finite()) {
        return Err("it is not a number");
    }
    let spacing = [length(x), length(y)];
    if !spacing.iter().all(|s| LENGTHS.contains(s)) {
        return Err("the size of a pixel is missing or not possible");
    }
    for i in 0..3 {
        (x[i], y[i]) = (x[i] / spacing[0], y[i] / spacing[1]);
    }
    if dot(x, y).abs() > STRAIGHT {
        return Err("rows and columns are not at a right angle, which DICOM has no words for");
    }
    // The rest of the rounding.
    let aside = dot(x, y);
    y = std::array::from_fn(|i| y[i] - aside * x[i]);
    let long = length(y);
    y = y.map(|v| v / long);
    let normal = cross(x, y);
    let known = LENGTHS.contains(&length(z));
    if slices == 1 && !known {
        z = normal;
    }
    let thick = length(z);
    if !LENGTHS.contains(&thick) {
        return Err("the distance of the images is missing or not possible");
    }
    if dot(z, normal).abs() < 0.2 * thick {
        return Err("the images lie beside each other instead of one over the other");
    }
    let mut turned = [false; 2];
    // To the left, the back and the feet, as images are looked at.
    let against = |v: Vec3| match main_axis(v) {
        2 => v[2] > 0.0,
        i => v[i] < 0.0,
    };
    for (i, (axis, count)) in [(&mut x, width), (&mut y, height)].into_iter().enumerate() {
        if against(*axis) {
            let far = spacing[i] * f64::from(count - 1);
            origin = std::array::from_fn(|k| origin[k] + axis[k] * far);
            // Without the sign of a zero.
            *axis = axis.map(|v| 0.0 - v);
            turned[i] = true;
        }
    }
    let last: Vec3 = std::array::from_fn(|i| origin[i] + z[i] * f64::from(slices - 1));
    if origin.iter().chain(&last).any(|v| v.abs() > FAR) {
        return Err("it is farther away than a kilometre");
    }
    Ok(Grid {
        origin,
        axes: [x, y],
        spacing,
        step: z,
        known,
        turned,
    })
}

fn is_packed(path: &Path) -> Result<bool> {
    let mut start = Vec::new();
    File::open(path)?.take(2).read_to_end(&mut start)?;
    Ok(start == [0x1F, 0x8B])
}

fn reader(path: &Path, packed: bool) -> Result<Box<dyn Read>> {
    let file = BufReader::with_capacity(1 << 18, File::open(path)?);
    Ok(match packed {
        true => Box::new(MultiGzDecoder::new(file)),
        false => Box::new(file),
    })
}

/// The other file of a pair: `a.hdr` and `a.img`, each perhaps with `.gz` behind it.
fn partner(path: &Path, ending: &str) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let short = match name
        .len()
        .checked_sub(3)
        .and_then(|n| name.split_at_checked(n))
    {
        Some((start, gz)) if gz.eq_ignore_ascii_case(".gz") => start,
        _ => name,
    };
    let stem = short.rsplit_once('.')?.0;
    let upper = ending.to_ascii_uppercase();
    [ending, &upper]
        .iter()
        .flat_map(|e| [format!("{stem}.{e}"), format!("{stem}.{e}.gz")])
        .map(|name| path.with_file_name(name))
        .find(|p| p.is_file())
}

/// The header that belongs to a file with values alone.
pub fn header_of(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let is_values = name.ends_with(".img") || name.ends_with(".img.gz");
    is_values.then(|| partner(path, "hdr"))?
}

impl Nifti {
    /// Also gives the file with the header, when `path` is the other one of a pair.
    pub fn open(path: &Path) -> Result<(PathBuf, Self)> {
        let path = header_of(path).unwrap_or(path.to_owned());
        let packed = is_packed(&path)?;
        let mut bytes = Vec::new();
        reader(&path, packed)?
            .take(HEADER_2 as u64)
            .read_to_end(&mut bytes)?;
        let found = Self::header(bytes, &path, packed)?;
        Ok((path, found))
    }

    fn header(bytes: Vec<u8>, path: &Path, packed: bool) -> Result<Self> {
        let size = *bytes.first_chunk::<4>().ok_or(Error::Unknown)?;
        let known = |n: i32| [HEADER_1, HEADER_2].contains(&(n.max(0) as usize));
        let little = i32::from_le_bytes(size);
        let big = !known(little);
        let size = if big {
            i32::from_be_bytes(size)
        } else {
            little
        };
        if !known(size) {
            return Err(Error::Unknown);
        }
        if bytes.len() < size as usize {
            return Err(Error::Damaged);
        }
        let header = Header { bytes, big };
        let f = Fields::read(&header, size as usize == HEADER_2)?;

        let count = usize::try_from(f.dim[0]).unwrap_or(0);
        if !(1..=7).contains(&count) {
            return Err(Error::Damaged);
        }
        let mut sizes = [1_u32; 7];
        for (size, dim) in sizes.iter_mut().zip(&f.dim[1..=count]) {
            *size = match u32::try_from(*dim) {
                Ok(n) => n,
                Err(_) if *dim < 0 => return Err(Error::Damaged),
                Err(_) => return Err(Error::TooLarge("the volume")),
            };
        }
        let [width, height, slices, times, more @ ..] = sizes;
        // Those that are not used may be 0.
        let (slices, times) = (slices.max(1), times.max(1));
        if more.iter().any(|n| *n > 1) {
            let what = "several values for each point of the volume";
            return Err(Error::Unsupported(what));
        }
        let stored = Stored::of(f.datatype)?;
        let [pixel, _] = stored.sizes();
        if f.bitpix != pixel as i64 * 8 {
            return Err(Error::Damaged);
        }
        picture::check(width, height, 1)?;
        if u64::from(slices) * u64::from(times) > MAX_IMAGES {
            return Err(Error::TooLarge("a file may have 50000 images"));
        }
        // At most 2^28 * 8 * 50000.
        let image = u64::from(width) * u64::from(height) * pixel as u64;
        let all = image * u64::from(slices) * u64::from(times);
        if all > MAX_VOLUME {
            return Err(Error::TooLarge("a volume may have 16 GB"));
        }
        let least = if f.single { f.least } else { 0 };
        let offset = match f.offset {
            // Old programs leave it out.
            0.0 => least,
            at if at.fract() == 0.0 && (0.0..1e9).contains(&at) => at as u64,
            _ => return Err(Error::Damaged),
        };
        if offset < least {
            return Err(Error::Damaged);
        }
        let (values, packed) = match f.single {
            true => (path.to_owned(), packed),
            false => {
                let values = partner(path, "img").ok_or(Error::NoValues)?;
                let packed = is_packed(&values)?;
                (values, packed)
            }
        };
        if !packed && std::fs::metadata(&values)?.len() < offset + all {
            return Err(Error::Damaged);
        }

        let unit = match f.units & 7 {
            1 => Unit::Metre,
            2 => Unit::Millimetre,
            3 => Unit::Micrometre,
            _ => Unit::Unknown,
        };
        let mm = match unit {
            Unit::Metre => 1000.0,
            Unit::Millimetre | Unit::Unknown => 1.0,
            Unit::Micrometre => 0.001,
        };
        let ms = match f.units & 0x38 {
            8 => Some(1000.0),
            16 => Some(1.0),
            24 => Some(0.001),
            _ => None,
        };
        let interval = ms
            .map(|ms| f.pixdim[4] * ms)
            .filter(|t| times > 1 && t.is_finite() && *t > 0.0 && *t < 1e9);
        let sizes = [width, height, slices];
        let mut places = Vec::new();
        for (from, code) in [(PlaceFrom::Qform, f.qform), (PlaceFrom::Sform, f.sform)] {
            if code > 0 {
                let to = match from {
                    PlaceFrom::Qform => f.by_quaternion(),
                    _ => f.by_rows(),
                };
                places.push(Placed {
                    from,
                    about: meaning(code),
                    grid: grid(to, mm, sizes),
                });
            }
        }
        if places.is_empty() {
            places.push(Placed {
                from: PlaceFrom::Nothing,
                about: "nothing",
                grid: grid(f.by_size(), mm, sizes),
            });
        }
        let scaled = f.slope.is_finite() && f.slope != 0.0 && f.intercept.is_finite();
        let scale = Scale {
            slope: f.slope,
            intercept: f.intercept,
        };
        let plain = scale.slope == 1.0 && scale.intercept == 0.0;
        let colour = stored.kind() == ValueKind::Rgb8;
        Ok(Self {
            width,
            height,
            slices,
            times,
            interval,
            scale: (scaled && !plain && !colour).then_some(scale),
            shown: Some(f.shown).filter(|[a, b]| a.is_finite() && b.is_finite() && a < b),
            unit,
            places,
            stored,
            big_endian: big,
            values,
            packed,
            offset,
        })
    }

    pub fn images(&self) -> u64 {
        u64::from(self.slices) * u64::from(self.times)
    }

    /// Of all values.
    pub fn bytes(&self) -> u64 {
        self.image_bytes() * self.images()
    }

    fn image_bytes(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height) * self.stored.sizes()[0] as u64
    }

    pub fn kind(&self) -> ValueKind {
        self.stored.kind()
    }

    /// Whether whole numbers keep their scale beside them. Others are calculated.
    pub(crate) fn keeps_scale(&self) -> bool {
        !matches!(self.kind(), ValueKind::F32 | ValueKind::F64)
    }

    /// The place that is taken when nobody chooses: that of the scanner, as in Horos. The first
    /// one that can be used.
    pub fn usual(&self) -> &Placed {
        let usable = self.places.iter().find(|p| p.grid.is_ok());
        usable.unwrap_or(&self.places[0])
    }

    pub fn placed(&self, from: PlaceFrom) -> &Placed {
        let found = self.places.iter().find(|p| p.from == from);
        found.unwrap_or(self.usual())
    }

    /// Whether both places are there and mean different ones: the farthest corner moves by
    /// more than a tenth of a millimetre.
    pub fn is_ambiguous(&self) -> bool {
        let [Ok(a), Ok(b)] = [PlaceFrom::Qform, PlaceFrom::Sform].map(|f| self.placed(f).grid)
        else {
            return false;
        };
        let corner = |g: &Grid, [x, y, z]: [u32; 3]| -> Vec3 {
            // Counted as in the file, as the two may be turned in different ways.
            let at = |i: usize, n: u32, count: u32| match g.turned[i] {
                true => f64::from(count - 1 - n) * g.spacing[i],
                false => f64::from(n) * g.spacing[i],
            };
            let (x, y) = (at(0, x, self.width), at(1, y, self.height));
            std::array::from_fn(|i| {
                g.origin[i] + g.axes[0][i] * x + g.axes[1][i] * y + g.step[i] * f64::from(z)
            })
        };
        let ends = [
            [0, self.width - 1],
            [0, self.height - 1],
            [0, self.slices - 1],
        ];
        (0..8).any(|n| {
            let at = std::array::from_fn(|i| ends[i][n >> i & 1]);
            let (a, b) = (corner(&a, at), corner(&b, at));
            length(std::array::from_fn(|i| a[i] - b[i])) > 0.1
        })
    }

    pub fn notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        for place in &self.places {
            let name = match place.from {
                PlaceFrom::Qform => "The position in the scanner (qform)",
                PlaceFrom::Sform => "The aligned position (sform)",
                PlaceFrom::Nothing => "The size of the voxels",
            };
            if let Err(why) = place.grid {
                out.push(format!("{name} cannot be used: {why}."));
            }
        }
        if self.unit == Unit::Unknown {
            out.push("It does not say its unit of length. Millimetres are taken.".into());
        }
        if self.times > 1 && self.interval.is_none() {
            out.push("It does not say the time from volume to volume.".into());
        }
        out
    }

    /// The values from an image on, one image after the other.
    pub(crate) fn from(&self, image: u64, cancel: &AtomicBool) -> Result<Values<'_>> {
        let skip = self.offset + image * self.image_bytes();
        let mut reader: Box<dyn Read> = match self.packed {
            true => {
                let mut reader = reader(&self.values, true)?;
                let mut left = skip;
                while left > 0 {
                    go_on(cancel)?;
                    let piece = left.min(1 << 22);
                    let read = std::io::copy(&mut (&mut reader).take(piece), &mut std::io::sink())?;
                    if read < piece {
                        return Err(Error::Damaged);
                    }
                    left -= piece;
                }
                reader
            }
            false => {
                let mut file = File::open(&self.values)?;
                file.seek(SeekFrom::Start(skip))?;
                Box::new(BufReader::with_capacity(1 << 18, file))
            }
        };
        // An empty read shows an error of the start.
        let _ = reader.read(&mut [])?;
        Ok(Values {
            of: self,
            reader,
            bytes: Vec::new(),
        })
    }

    /// The one that was chosen, or the usual one.
    pub fn place(&self, chosen: Option<PlaceFrom>) -> &Placed {
        chosen.map_or(self.usual(), |from| self.placed(from))
    }

    /// Least and greatest value to be shown: those of the file, or those of three images of the
    /// first volume. The first image is often empty, and would give no window for the others.
    pub(crate) fn window(&self, cancel: &AtomicBool) -> Result<Option<[f64; 2]>> {
        if self.shown.is_some() || self.kind() == ValueKind::Rgb8 {
            return Ok(self.shown.filter(|_| self.kind() != ValueKind::Rgb8));
        }
        let mut range = [f64::INFINITY, f64::NEG_INFINITY];
        let mut images = [1, 2, 3].map(|n| u64::from(self.slices) * n / 4).to_vec();
        images.dedup();
        for image in images {
            let picture = self.from(image, cancel)?.next([false; 2])?;
            let values = picture.bytes.chunks_exact(self.kind().sample());
            for value in values.map(|b| picture::value(self.kind(), b)) {
                if value.is_finite() {
                    range = [range[0].min(value), range[1].max(value)];
                }
            }
        }
        let scale = self.scale.filter(|_| self.keeps_scale());
        let [a, b] = range.map(|v| scale.map_or(v, |s| v * s.slope + s.intercept));
        let range = [a.min(b), a.max(b)];
        Ok(Some(range).filter(|[a, b]| (b - a).is_finite() && a < b))
    }

    /// As it will be stored.
    pub fn picture(
        &self,
        image: u64,
        place: Option<PlaceFrom>,
        cancel: &AtomicBool,
    ) -> Result<Picture> {
        let turned = self.place(place).grid.map_or([false; 2], |g| g.turned);
        self.from(image, cancel)?.next(turned)
    }
}

pub(crate) struct Values<'a> {
    of: &'a Nifti,
    reader: Box<dyn Read>,
    bytes: Vec<u8>,
}

impl Values<'_> {
    pub fn next(&mut self, turned: [bool; 2]) -> Result<Picture> {
        let n = self.of;
        // The header of a packed file may lie, so the memory grows with what is there.
        self.bytes.clear();
        let wanted = n.image_bytes();
        let read = (&mut self.reader)
            .take(wanted)
            .read_to_end(&mut self.bytes)?;
        if (read as u64) < wanted {
            return Err(Error::Damaged);
        }
        let bytes = &mut self.bytes;
        let [pixel, sample] = n.stored.sizes();
        if n.big_endian && sample > 1 {
            bytes.chunks_exact_mut(sample).for_each(<[u8]>::reverse);
        }
        // The file goes row by row, DICOM too.
        let row = n.width as usize * pixel;
        if turned[1] {
            let (rows, mut out) = (bytes.chunks_exact(row).rev(), Vec::new());
            rows.for_each(|r| out.extend_from_slice(r));
            *bytes = out;
        }
        if turned[0] {
            for row in bytes.chunks_exact_mut(row) {
                row.reverse();
                row.chunks_exact_mut(pixel).for_each(<[u8]>::reverse);
            }
        }
        let mut changes = Vec::new();
        let scale = n.scale.filter(|_| !n.keeps_scale());
        let scaled = |v: f64| scale.map_or(v, |s| v * s.slope + s.intercept);
        let bytes = match (n.stored, scale) {
            (Stored::Rgba, _) => picture::on_white::<4>(bytes, false, &mut changes),
            (Stored::I64, _) => exact(bytes, |b| i64::from_le_bytes(b).into())?
                .flat_map(|v| scaled(v).to_le_bytes())
                .collect(),
            (Stored::U64, _) => exact(bytes, |b| u64::from_le_bytes(b).into())?
                .flat_map(|v| scaled(v).to_le_bytes())
                .collect(),
            (Stored::Plain(ValueKind::F32), Some(_)) => {
                let all = bytes.as_chunks::<4>().0.iter();
                let all = all.map(|b| scaled(f32::from_le_bytes(*b).into()) as f32);
                all.flat_map(f32::to_le_bytes).collect()
            }
            (Stored::Plain(ValueKind::F64), Some(_)) => {
                let all = bytes.as_chunks::<8>().0.iter();
                let all = all.map(|b| scaled(f64::from_le_bytes(*b)));
                all.flat_map(f64::to_le_bytes).collect()
            }
            (Stored::Plain(_), _) => bytes.clone(),
        };
        Ok(Picture {
            width: n.width,
            height: n.height,
            kind: n.kind(),
            bytes,
            changes,
            lossy: None,
        })
    }
}

/// Whole numbers with 64 bits, when none of them is rounded.
fn exact(bytes: &[u8], read: fn([u8; 8]) -> i128) -> Result<impl Iterator<Item = f64>> {
    let all = || bytes.as_chunks::<8>().0.iter().map(move |b| read(*b));
    if all().any(|v| v.abs() > 1 << 53) {
        let what = "whole numbers that are too large to be stored without rounding";
        return Err(Error::Unsupported(what));
    }
    Ok(all().map(|v| v as f64))
}
