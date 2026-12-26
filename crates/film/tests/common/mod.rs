//! Made-up images. No file is read.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;
use viewer_engine::{
    CancelToken, FileHeader, FrameHeader, FrameSource, ImageInfo, LoadError, LoadedFrame,
    PixelUnit, Viewport,
};
use viewer_film::{Film, Outcome, Picture, Result, Surface, Typesetter};
use viewer_types::{Frame, FrameRef, Pixels, PlaneGeometry, VoiFunction, Window};

pub struct Image {
    pub name: &'static str,
    pub size: [u32; 2],
    /// Between columns, between rows.
    pub spacing: Option<[f64; 2]>,
    pub at_detector: bool,
    /// The size of the pixels is, and has taken the position away.
    pub by_hand: bool,
    /// The values of the pixels are.
    pub changed: bool,
    pub value: fn(u32, u32) -> f32,
}

impl Default for Image {
    fn default() -> Self {
        Self {
            name: "Example^Anna",
            size: [256, 256],
            spacing: Some([0.5, 0.5]),
            at_detector: false,
            by_hand: false,
            changed: false,
            value: |_, _| 0.0,
        }
    }
}

impl Image {
    pub fn load(&self) -> LoadedFrame {
        let [width, height] = self.size;
        let geometry = self
            .spacing
            .filter(|_| !self.at_detector && !self.by_hand)
            .map(|[col, row]| PlaneGeometry {
                origin: [-60.0, -60.0, 12.0],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 1.0, 0.0],
                col_spacing: col,
                row_spacing: row,
            });
        let file = FileHeader {
            study_uid: Some(format!("1.2.{}", self.name.len())),
            patient_name: Some(self.name.into()),
            patient_id: Some("EX-0100".into()),
            patient_birth_date: Some("19700131".into()),
            patient_sex: Some("F".into()),
            modality: Some("CT".into()),
            study_date: Some("20240229".into()),
            study_description: Some("Made-up study".into()),
            series_description: Some("Lines".into()),
            series_number: Some(3),
            ..FileHeader::default()
        };
        let header = FrameHeader {
            file: Arc::new(file),
            width,
            height,
            geometry,
            pixel_spacing: self.spacing,
            spacing_at_detector: self.at_detector,
            by_hand: self.by_hand,
            changed: self.changed,
            pixel_aspect: self.spacing.map_or(1.0, |[c, r]| r / c),
            slice_thickness: Some(5.0),
            unit: PixelUnit::Hounsfield,
            ..FrameHeader::default()
        };
        let value = self.value;
        let values = (0..height).flat_map(|y| (0..width).map(move |x| value(x, y)));
        let frame = Frame {
            width,
            height,
            pixels: Pixels::Gray(values.collect()),
            inverted: false,
            geometry,
            pixel_spacing: self.spacing,
            default_window: Some(Window {
                center: 500.5,
                width: 1001.0,
            }),
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        LoadedFrame::new(frame, Arc::new(header))
    }
}

#[derive(Default)]
pub struct Source(pub HashMap<FrameRef, LoadedFrame>);

impl Source {
    /// Puts an image in and shows it whole.
    pub fn add(&mut self, image: &Image) -> Picture {
        let loaded = image.load();
        let source = FrameRef {
            path: format!("{}", self.0.len()).into(),
            frame: 0,
        };
        let mut viewport = Viewport::new(1, [512.0; 2]);
        viewport.set_image(ImageInfo::of(&loaded));
        let picture = Picture {
            source: source.clone(),
            header: Arc::clone(&loaded.header),
            viewport,
            maker: None,
            marks: [].into(),
            withheld: 0,
            shutter: None,
        };
        self.0.insert(source, loaded);
        picture
    }
}

impl FrameSource for Source {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        let loaded = self.0.get(frame).ok_or(LoadError::Panicked)?;
        Ok((*loaded.header).clone())
    }

    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        cancel.check()?;
        self.0.get(frame).cloned().ok_or(LoadError::Panicked)
    }
}

pub struct Dots {
    pub surface: Surface,
    pub rgb: Vec<u8>,
    pub outcome: Outcome,
}

impl Dots {
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let at = (y as usize * self.surface.size[0] as usize + x as usize) * 3;
        self.rgb[at..at + 3].try_into().unwrap()
    }

    pub fn png(&self, path: &std::path::Path) {
        let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut png = png::Encoder::new(file, self.surface.size[0], self.surface.size[1]);
        png.set_color(png::ColorType::Rgb);
        let mut png = png.write_header().unwrap();
        png.write_image_data(&self.rgb).unwrap();
    }
}

pub fn draw(film: &Film, page: usize, surface: Surface, source: &Source, rows: u32) -> Dots {
    let mut rgb = Vec::new();
    let mut texts = Typesetter::default();
    let mut next = 0;
    let outcome = film
        .render(
            page,
            &surface,
            source,
            &mut texts,
            &CancelToken::default(),
            rows,
            &mut |band| {
                assert_eq!(band.first_row, next);
                assert!(band.rows <= rows);
                next += band.rows;
                rgb.extend_from_slice(band.rgb);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(next, surface.size[1]);
    Dots {
        surface,
        rgb,
        outcome,
    }
}
