//! Modules written as text, and images made from a formula.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use viewer_plugin::{
    Control, Ended, ImageInfo, Images, Input, Job, Limits, Manifest, Module, Output, run,
};

pub const IMPORTS: &str = r#"
  (import "viewer_v1" "input_length" (func $input_length (result i32)))
  (import "viewer_v1" "input_read" (func $input_read (param i32)))
  (import "viewer_v1" "frame_read" (func $frame_read (param i32 i32 i32)))
  (import "viewer_v1" "mask_read" (func $mask_read (param i32 i32 i32)))
  (import "viewer_v1" "frame_write" (func $frame_write (param i32 i32 i32)))
  (import "viewer_v1" "output" (func $output (param i32 i32)))
  (import "viewer_v1" "progress" (func $progress (param f64)))
  (import "viewer_v1" "fail" (func $fail (param i32 i32)))
"#;

pub fn manifest(more: &str) -> Vec<u8> {
    let start = r#"{"interface":1,"id":"test","name":"Test","version":"1.0","author":"Nobody","#;
    format!("{start}{more}}}").into_bytes()
}

pub const IMAGES: &str = r#""kind":"imageFilter","works_on":"series","gives":["images"]"#;
pub const MESSAGE: &str = r#""kind":"other","works_on":"series","gives":["message"]"#;

pub fn wasm(functions: &str) -> Vec<u8> {
    let text = format!("(module {IMPORTS} (memory (export \"memory\") 1) {functions})");
    wat::parse_str(text).unwrap()
}

pub const WIDTH: u32 = 8;
pub const HEIGHT: u32 = 6;

/// Value = 100 * image + column + 10 * row.
#[derive(Default)]
pub struct Made {
    pub written: Mutex<Vec<(usize, Vec<f32>)>>,
    pub reads: Mutex<Vec<usize>>,
}

pub fn value(image: usize, column: usize, row: usize) -> f32 {
    (100 * image + column + 10 * row) as f32
}

impl Images for Made {
    fn read(&self, image: usize) -> Result<Arc<[f32]>, String> {
        self.reads.lock().unwrap().push(image);
        let pixel = |n: usize| value(image, n % WIDTH as usize, n / WIDTH as usize);
        Ok((0..(WIDTH * HEIGHT) as usize).map(pixel).collect())
    }

    fn mask(&self, roi: usize) -> Option<Vec<u8>> {
        // The second one has no area.
        (roi != 1).then(|| (0..WIDTH * HEIGHT).map(|n| u8::from(n % 2 == 0)).collect())
    }

    fn write(&self, image: usize, values: Vec<f32>) -> Result<(), String> {
        self.written.lock().unwrap().push((image, values));
        Ok(())
    }
}

pub fn input(images: usize) -> Input {
    let image = ImageInfo {
        columns: WIDTH,
        rows: HEIGHT,
        ..Default::default()
    };
    Input {
        images: vec![image; images],
        write: [0, images],
        ..Default::default()
    }
}

pub fn go(
    more: &str,
    functions: &str,
    input: Input,
) -> (Result<Output, Ended>, Arc<Made>, Arc<Control>) {
    let manifest = Arc::new(Manifest::read(&manifest(more)).unwrap());
    let module = Module::new(&wasm(functions), &manifest).unwrap();
    let images = Arc::new(Made::default());
    let job = Job {
        manifest,
        input,
        images: images.clone(),
        limits: Limits {
            seconds: 1,
            threads: 3,
        },
    };
    let control = Arc::new(Control::default());
    let out = run(&module, job, &control);
    (out, images, control)
}
