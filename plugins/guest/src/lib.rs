//! What a plug-in sees of the program, for plug-ins in Rust. Everything here goes through the
//! eight functions at the end of this file; a plug-in in another language needs only those.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Makes a function the start of the plug-in.
#[macro_export]
macro_rules! plugin {
    ($start:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn run() {
            $crate::tell_panics();
            $start($crate::input());
        }
    };
}

#[derive(Clone, Debug, Deserialize)]
pub struct Input {
    /// Only one image is wanted, to look at it.
    pub preview: bool,
    pub parameters: BTreeMap<String, Value>,
    pub images: Vec<Image>,
    pub series: Vec<Series>,
    /// The image that is shown, as a place in `images`.
    pub current: Option<usize>,
    /// The images to write, from the first up to but without the second.
    pub write: [usize; 2],
    /// When the images are one volume.
    pub volume: Option<Volume>,
    pub rois: Vec<InputRoi>,
    pub patient: Option<Patient>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Switch(bool),
    Number(f64),
    Text(String),
}

#[derive(Clone, Debug, Deserialize)]
pub struct Image {
    /// A place in `series`.
    pub series: usize,
    pub number: Option<i32>,
    pub columns: u32,
    pub rows: u32,
    pub colour: bool,
    pub unit: String,
    /// Between columns, and between rows, in mm.
    pub spacing: Option<[f64; 2]>,
    /// The user has calibrated the spacing, so it is not that of the file. Older programs do
    /// not say it, as the next one.
    #[serde(default)]
    pub size_by_hand: bool,
    /// The user has changed values of this image.
    #[serde(default)]
    pub values_by_hand: bool,
    /// Nobody knows which side of the body is which, as with images made of raw data: the
    /// position and the directions are right between the images only.
    #[serde(default)]
    pub sides_unknown: bool,
    /// The centre of the first pixel, in mm to the left, to the back and to the head.
    pub position: Option<[f64; 3]>,
    pub directions: Option<Directions>,
    /// Centre and width.
    pub window: Option<[f64; 2]>,
}

impl Image {
    pub fn pixels(&self) -> usize {
        self.columns as usize * self.rows as usize
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Directions {
    pub columns: [f64; 3],
    pub rows: [f64; 3],
}

#[derive(Clone, Debug, Deserialize)]
pub struct Series {
    pub number: Option<i32>,
    pub modality: String,
    pub description: String,
    pub images: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Volume {
    /// Places in `images`, one above the other.
    pub order: Vec<usize>,
    /// In mm.
    pub distance: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct InputRoi {
    pub image: usize,
    pub name: String,
    pub kind: String,
    pub selected: bool,
    pub area: bool,
    pub points: Vec<[f64; 2]>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Patient {
    pub name: String,
    pub id: String,
    pub born: String,
    pub sex: String,
}

impl Input {
    pub fn number(&self, id: &str) -> f64 {
        match self.parameters.get(id) {
            Some(Value::Number(v)) => *v,
            _ => fail(&format!("There is no number {id} in plugin.json.")),
        }
    }

    pub fn switch(&self, id: &str) -> bool {
        match self.parameters.get(id) {
            Some(Value::Switch(v)) => *v,
            _ => fail(&format!("There is no switch {id} in plugin.json.")),
        }
    }

    /// Of a text, or the id of what was chosen.
    pub fn text(&self, id: &str) -> &str {
        match self.parameters.get(id) {
            Some(Value::Text(v)) => v,
            _ => fail(&format!("There is no text {id} in plugin.json.")),
        }
    }

    /// The values of an image, row by row.
    pub fn frame(&self, image: usize) -> Vec<f32> {
        let mut values = vec![0.0; self.images[image].pixels()];
        // SAFETY: the program writes exactly so many values there.
        unsafe { host::frame_read(image as u32, values.as_mut_ptr(), values.len()) };
        values
    }

    /// 1 for each pixel of its image that is inside the ROI, by the same rule as the values
    /// that the program shows.
    pub fn mask(&self, roi: usize) -> Vec<u8> {
        let mut inside = vec![0; self.images[self.rois[roi].image].pixels()];
        // SAFETY: the program writes exactly so many bytes there.
        unsafe { host::mask_read(roi as u32, inside.as_mut_ptr(), inside.len()) };
        inside
    }
}

/// Each image that was asked for, once.
pub fn write_frame(image: usize, values: &[f32]) {
    // SAFETY: the program only reads them.
    unsafe { host::frame_write(image as u32, values.as_ptr(), values.len()) }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Output {
    pub rois: Vec<NewRoi>,
    pub table: Option<Table>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct NewRoi {
    pub image: usize,
    pub name: String,
    pub comment: String,
    pub shape: Shape,
}

/// Points are column and row. Whole numbers are the centres of pixels.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Point([f64; 2]),
    Line([[f64; 2]; 2]),
    Rectangle([[f64; 2]; 2]),
    Oval { center: [f64; 2], radii: [f64; 2] },
    Polygon(Vec<[f64; 2]>),
    Curve(Vec<[f64; 2]>),
    OpenPolygon(Vec<[f64; 2]>),
    Mask(Mask),
}

/// Pixels row by row: so many outside, so many inside, and so on.
#[derive(Clone, Debug, Serialize)]
pub struct Mask {
    pub column: u32,
    pub row: u32,
    pub width: u32,
    pub height: u32,
    pub runs: Vec<u32>,
}

impl Mask {
    /// Of a whole image. `None` when no pixel is inside.
    pub fn of(image: &Image, inside: &[bool]) -> Option<Self> {
        inside.contains(&true).then(|| {
            let mut runs = vec![0];
            let mut now = false;
            for v in inside {
                if *v != now {
                    runs.push(0);
                    now = *v;
                }
                if let Some(run) = runs.last_mut() {
                    *run += 1;
                }
            }
            Self {
                column: 0,
                row: 0,
                width: image.columns,
                height: image.rows,
                runs,
            }
        })
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Table {
    pub title: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Column {
    pub name: String,
    pub unit: String,
    pub decimals: u8,
}

impl Column {
    pub fn new(name: &str, unit: &str, decimals: u8) -> Self {
        Self {
            name: name.into(),
            unit: unit.into(),
            decimals,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum Cell {
    Number(f64),
    Text(String),
    Empty,
}

impl<T: Into<f64>> From<Option<T>> for Cell {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Empty, |v| Self::Number(v.into()))
    }
}

impl Output {
    /// Everything but images. Once.
    pub fn give(&self) {
        let json = serde_json::to_vec(self).unwrap_or_default();
        // SAFETY: the program only reads it.
        unsafe { host::output(json.as_ptr(), json.len()) }
    }
}

/// From 0 to 1. Written images count by themselves.
pub fn progress(done: f64) {
    // SAFETY: takes no pointer.
    unsafe { host::progress(done) }
}

/// Ends the run with a sentence for the user.
pub fn fail(why: &str) -> ! {
    // SAFETY: the program only reads it. It does not come back.
    unsafe { host::fail(why.as_ptr(), why.len()) };
    std::process::abort()
}

#[doc(hidden)]
pub fn tell_panics() {
    std::panic::set_hook(Box::new(|info| fail(&info.to_string())));
}

#[doc(hidden)]
pub fn input() -> Input {
    // SAFETY: takes no pointer.
    let mut json = vec![0; unsafe { host::input_length() }];
    // SAFETY: the program writes exactly as many bytes as it said.
    unsafe { host::input_read(json.as_mut_ptr()) };
    match serde_json::from_slice(&json) {
        Ok(input) => input,
        Err(e) => fail(&format!("The input cannot be read: {e}")),
    }
}

mod host {
    #[link(wasm_import_module = "viewer_v1")]
    unsafe extern "C" {
        pub fn input_length() -> usize;
        pub fn input_read(to: *mut u8);
        pub fn frame_read(image: u32, to: *mut f32, count: usize);
        pub fn mask_read(roi: u32, to: *mut u8, count: usize);
        pub fn frame_write(image: u32, from: *const f32, count: usize);
        pub fn output(from: *const u8, length: usize);
        pub fn progress(done: f64);
        pub fn fail(from: *const u8, length: usize);
    }
}
