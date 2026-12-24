use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use viewer_engine::{CancelToken, FileHeader, FrameHeader, LoadError, LoadedFrame, PixelUnit};
use viewer_mpr::*;
use viewer_types::{Frame, Pixels, PlaneGeometry, Vec3, VoiFunction, Window};

pub type Field = Arc<dyn Fn(Vec3) -> f64 + Send + Sync>;

type Adjust = Arc<dyn Fn(usize, &mut FrameHeader) + Send + Sync>;
type Spoil = Arc<dyn Fn(usize, &mut Frame) -> Result<(), LoadError> + Send + Sync>;

/// A made-up series. Each image is the field at its pixel centres.
#[derive(Clone)]
pub struct Phantom {
    pub size: [u32; 2],
    pub planes: Vec<Option<PlaneGeometry>>,
    pub field: Field,
    pub header: FrameHeader,
    pub loads: Arc<AtomicUsize>,
    /// Changes one header.
    pub adjust: Adjust,
    /// Changes one decoded image.
    pub spoil: Spoil,
}

impl Phantom {
    pub fn new(
        size: [u32; 2],
        planes: Vec<PlaneGeometry>,
        field: impl Fn(Vec3) -> f64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            size,
            planes: planes.into_iter().map(Some).collect(),
            field: Arc::new(field),
            header: FrameHeader {
                unit: PixelUnit::Hounsfield,
                // Always as thick as they need to be: no gaps and no warning.
                slice_thickness: Some(100.0),
                ..FrameHeader::default()
            },
            loads: Arc::default(),
            adjust: Arc::new(|_, _| {}),
            spoil: Arc::new(|_, _| Ok(())),
        }
    }

    pub fn loads(&self) -> usize {
        self.loads.load(Ordering::SeqCst)
    }

    pub fn head(&self, index: usize) -> FrameHeader {
        let mut h = FrameHeader {
            file: Arc::new(FileHeader {
                study_uid: Some("1.2.1".into()),
                series_uid: Some("1.2.2".into()),
                instance_uid: Some(format!("1.2.3.{index}")),
                frame_of_reference_uid: Some("1.2.4".into()),
                instance_number: Some(index as i32 + 1),
                ..FileHeader::default()
            }),
            width: self.size[0],
            height: self.size[1],
            geometry: self.planes[index],
            ..self.header.clone()
        };
        (self.adjust)(index, &mut h);
        h
    }

    pub fn image(&self, index: usize) -> Result<LoadedFrame, LoadError> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        let header = self.head(index);
        let plane = self.planes[index];
        let mut values = Vec::new();
        for r in 0..self.size[1] {
            for c in 0..self.size[0] {
                values.push(match plane {
                    Some(p) => (self.field)(pixel(&p, f64::from(c), f64::from(r))) as f32,
                    None => 0.0,
                });
            }
        }
        let mut frame = Frame {
            width: self.size[0],
            height: self.size[1],
            pixels: Pixels::Gray(values.into()),
            inverted: false,
            geometry: plane,
            pixel_spacing: None,
            default_window: Some(Window {
                center: 40.0 + index as f64,
                width: 400.0,
            }),
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        (self.spoil)(index, &mut frame)?;
        Ok(LoadedFrame::new(frame, Arc::new(header)))
    }

    pub fn build(&self) -> Result<SeriesVolume, BuildError> {
        self.build_with(&BuildOptions::default())
    }

    pub fn build_with(&self, options: &BuildOptions) -> Result<SeriesVolume, BuildError> {
        build_volume(self, options, &CancelToken::default(), &mut |_| {})
    }
}

impl Frames for Phantom {
    fn len(&self) -> usize {
        self.planes.len()
    }

    fn header(&self, index: usize, _: &CancelToken) -> Result<Arc<FrameHeader>, LoadError> {
        Ok(Arc::new(self.head(index)))
    }

    fn load(&self, index: usize, _: &CancelToken) -> Result<Arc<LoadedFrame>, LoadError> {
        self.image(index).map(Arc::new)
    }
}

/// Patient position of a pixel, by the formula of PS3.3 C.7.6.2.1.1.
pub fn pixel(p: &PlaneGeometry, c: f64, r: f64) -> Vec3 {
    let x = p.origin[0] + p.row_dir[0] * p.col_spacing * c + p.col_dir[0] * p.row_spacing * r;
    let y = p.origin[1] + p.row_dir[1] * p.col_spacing * c + p.col_dir[1] * p.row_spacing * r;
    let z = p.origin[2] + p.row_dir[2] * p.col_spacing * c + p.col_dir[2] * p.row_spacing * r;
    [x, y, z]
}

pub fn plane(origin: Vec3, row_dir: Vec3, col_dir: Vec3, spacing: [f64; 2]) -> PlaneGeometry {
    PlaneGeometry {
        origin,
        row_dir,
        col_dir,
        col_spacing: spacing[0],
        row_spacing: spacing[1],
    }
}

/// Axial slices of 1 mm pixels at these heights.
pub fn axial(heights: &[f64]) -> Vec<PlaneGeometry> {
    heights
        .iter()
        .map(|z| plane([-5.0, -4.0, *z], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0; 2]))
        .collect()
}

pub fn even(n: u32, step: f64) -> Vec<f64> {
    (0..n).map(|i| f64::from(i) * step).collect()
}

pub fn dist(a: Vec3, b: Vec3) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

pub fn dot3(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Linear, so trilinear interpolation must give it back exactly, also in a sheared volume.
pub fn ramp(p: Vec3) -> f64 {
    10.0 + 2.0 * p[0] - 3.0 * p[1] + 0.5 * p[2]
}

/// Repeatable numbers (xorshift).
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn between(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn index(&mut self, n: u64) -> usize {
        (self.next() >> 20) as usize % n as usize
    }
}
