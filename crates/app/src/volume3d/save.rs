//! Pictures of the window as files: PNG for other programs, and a secondary capture in the
//! study. What is saved is drawn once more without a screen, so that nothing that happens to
//! lie over the window gets into it, and no name that is not wanted.

use super::draw;
use super::gpu::{Gfx, Paint, Picture, Shown};
use super::scene::{Mode, Scene};
use super::stereo::How;
use crate::made::{self, Made};
use crate::roi::derived::one_patient;
use crate::tasks::{Bus, Message, Services};
use crate::{feature::Request, theme};
use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use eframe::egui::{self, ClippedPrimitive, Rect, TexturesDelta, pos2, vec2};
use eframe::{egui_wgpu, wgpu};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use viewer_dicom_core::{DicomFile, ImageSides, SIDES_UNKNOWN, sides_are_unknown};
use viewer_library::{ImageId, Library, Received, SeriesId, StudyId};
use viewer_render::{RenderError, headless};

const SECONDARY_CAPTURE: &str = "1.2.840.10008.5.1.4.1.1.7";
const EXPLICIT_LITTLE_ENDIAN: &str = "1.2.840.10008.1.2.1";
const IMPLEMENTATION: &str = "2.25.176320958841127703526419985304617720943";
/// In the library folder. A file is here only until the library has taken it.
const FOLDER: &str = "3d-saving";

/// Red, green and blue of each pixel.
#[derive(Clone, Debug, PartialEq)]
pub struct Pixels {
    pub rgb: Vec<u8>,
    pub size: [u32; 2],
}

/// The picture of a window as it was at a moment, ready to be drawn on another thread.
pub struct Drawing {
    /// One picture, or one for each eye.
    paints: Vec<Paint>,
    /// The window goes on while a file is written.
    _held: Vec<Arc<()>>,
    stereo: How,
    /// Of one of them.
    each: [u32; 2],
    size: [u32; 2],
    scale: f32,
    shapes: Vec<ClippedPrimitive>,
    textures: Vec<TexturesDelta>,
    /// What is measured in it and which bodies there are, for those who write the text
    /// themselves.
    pub drawings: Vec<crate::roi::Drawing>,
    pub about: About,
}

/// What a file says about its picture. Nothing here names a patient.
#[derive(Clone, Debug, PartialEq)]
pub struct About {
    pub kind: String,
    /// To the right and down, as DICOM has it. Empty in a perspective picture, where it is not
    /// the same everywhere.
    pub directions: Option<[String; 2]>,
    pub marks: Vec<String>,
    /// The measurements that are drawn in it.
    pub measured: Option<String>,
    /// The series on top, which the picture is made of too.
    pub top: Option<Referenced>,
    /// Name of the patient and series are in the pixels.
    pub named: bool,
}

/// Another series in the library that a picture is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Referenced(pub SeriesId);

/// Files of the series that a picture is made of: one image of each.
pub struct Sources {
    base: DicomFile,
    top: Option<DicomFile>,
    /// The study that the first one itself belongs to.
    pub study: StudyId,
}

impl Sources {
    pub fn open(
        library: &Library,
        series: SeriesId,
        top: Option<Referenced>,
    ) -> Result<Self, String> {
        let open = |series: SeriesId| {
            let files = library.series_files(series).map_err(|e| e.to_string())?;
            let file = files.iter().find(|f| f.has_pixels);
            let file = file.ok_or("the files of the series are gone")?;
            let source = DicomFile::open(&file.path).map_err(|e| e.to_string())?;
            Ok::<_, String>((source, file.study))
        };
        one_patient(library, [Some(series), top.map(|t| t.0)])?;
        let (base, study) = open(series)?;
        let top = top.map(|t| open(t.0)).transpose()?;
        Ok(Self {
            base,
            top: top.map(|t| t.0),
            study,
        })
    }
}

/// What a picture of one series also has to say when another one is in it.
fn add_top(obj: &mut InMemDicomObject, base: &DicomFile, top: &DicomFile) {
    let mut put = |tag: Tag, vr: VR, value: PrimitiveValue| {
        obj.put(DataElement::new(tag, vr, value));
    };
    if text_of(top, tags::LOSSY_IMAGE_COMPRESSION).as_deref() == Some("01") {
        put(tags::LOSSY_IMAGE_COMPRESSION, VR::CS, "01".into());
    }
    if text_of(top, tags::BURNED_IN_ANNOTATION).as_deref() == Some("YES") {
        put(tags::BURNED_IN_ANNOTATION, VR::CS, "YES".into());
    }
    if sides_are_unknown(top) {
        let value = reference_indicator(top);
        put(tags::POSITION_REFERENCE_INDICATOR, VR::LO, value);
    }
    let related = [base, top].into_iter().filter_map(|file| {
        let mut item = InMemDicomObject::new_empty();
        for tag in [tags::STUDY_INSTANCE_UID, tags::SERIES_INSTANCE_UID] {
            let uid = PrimitiveValue::from(text_of(file, tag)?);
            item.put(DataElement::new(tag, VR::UI, uid));
        }
        // Type 2, and there is no code for it.
        let empty = DataSetSequence::<InMemDicomObject>::empty();
        let purpose = tags::PURPOSE_OF_REFERENCE_CODE_SEQUENCE;
        item.put(DataElement::new(purpose, VR::SQ, empty));
        Some(item)
    });
    let related: Vec<_> = related.collect();
    let related = DataSetSequence::from(related);
    obj.put(DataElement::new(
        tags::RELATED_SERIES_SEQUENCE,
        VR::SQ,
        related,
    ));
    // The side of a paired part, only if it is that of both.
    if image_laterality(top).is_some_and(|s| Some(s) != image_laterality(base)) {
        obj.remove_element(tags::IMAGE_LATERALITY);
    }
    let side = text_of(top, tags::LATERALITY);
    if side.is_some() && side != text_of(base, tags::LATERALITY) {
        obj.put(DataElement::new(
            tags::LATERALITY,
            VR::CS,
            PrimitiveValue::from(""),
        ));
    }
}

/// The pictures of a window in its study.
#[derive(Default)]
pub struct Saving {
    pub with_name: bool,
    /// Those of one window are one series.
    series: Option<(String, u32)>,
    job: Option<Receiver<Result<Option<String>, String>>>,
    pub said: Option<Result<String, String>>,
}

impl Saving {
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    /// Before each frame.
    pub fn logic(&mut self) {
        let Some(job) = &self.job else {
            return;
        };
        let result = match job.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("The picture could not be saved.".into()),
        };
        self.job = None;
        self.said = result.transpose();
    }
}

impl Scene {
    /// The full picture of the present state is on the screen.
    pub fn is_full(&self) -> bool {
        let full = |p: &Picture| p.shown().is_some_and(|s| s.is_full());
        full(&self.picture)
            && (!self.stereo.is_on() || full(&self.right.picture))
            && self.settled(true)
            && self.error().is_none()
    }

    /// What is on the screen now. `None` for drafts and while anything is missing.
    pub fn drawing(
        &mut self,
        gfx: &Arc<Gfx>,
        scale: f32,
        patient: Option<&str>,
    ) -> Option<Drawing> {
        if !self.is_full() {
            return None;
        }
        let stereo = self.stereo.how;
        let beside = stereo == How::SideBySide;
        let each = self.seen_size();
        let size = [each[0] * if beside { 2 } else { 1 }, each[1]];
        let points = vec2(each[0] as f32, each[1] as f32) / scale;
        let rect = Rect::from_min_size(pos2(0.0, 0.0), points);
        let paint = |p: &Picture| p.paint(gfx, rect, self.looks(p));
        let mut paints = vec![paint(&self.picture)?];
        if self.stereo.is_on() {
            paints.push(paint(&self.right.picture)?);
        }
        let pictures = [&self.picture, &self.right.picture];
        let held = pictures.iter().filter_map(|p| p.shown()).map(Shown::hold);
        let held = held.collect();
        let mut marks = self.marks();
        marks.push("Not for diagnostic use".into());
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut textures = Vec::new();
        let mut shapes = Vec::new();
        // Fonts are there from the second frame on.
        for _ in 0..2 {
            let mut input = egui::RawInput {
                screen_rect: Some(rect.with_max_x(size[0] as f32 / scale)),
                ..Default::default()
            };
            let root = input.viewports.entry(input.viewport_id).or_default();
            root.native_pixels_per_point = Some(scale);
            let output = ctx.run_pass(input, |ctx| {
                let painter = ctx.layer_painter(egui::LayerId::background());
                draw::saved(&painter, self, rect, scale, patient, &marks);
                if beside {
                    let rect = rect.translate(vec2(points.x, 0.0));
                    self.swap_eyes();
                    draw::saved(&painter, self, rect, scale, patient, &marks);
                    self.swap_eyes();
                }
            });
            textures.push(output.textures_delta);
            shapes = output.shapes;
        }
        let mut drawings = self.bodies_on_picture();
        drawings.extend(self.drawn_on_picture());
        if beside {
            self.swap_eyes();
            let mut other = self.bodies_on_picture();
            other.extend(self.drawn_on_picture());
            self.swap_eyes();
            // One that leaves the picture of an eye would go on in that of the other one.
            let is_inside = |d: &crate::roi::Drawing| d.is_inside(each);
            drawings.retain(is_inside);
            other.retain(is_inside);
            drawings.extend(other.into_iter().map(|d| d.moved_right(f64::from(each[0]))));
        }
        let rendering = match self.seen_mode() {
            Mode::Volume if self.shows_measures() => {
                Some("Rendering: ends of lengths depend on what is shown".to_owned())
            }
            Mode::Volume => Some("Rendering: not for measurements".to_owned()),
            _ => None,
        };
        let letters = self.letters();
        let parallel = self.pixel_mm().is_some() && !self.volume.sides_unknown();
        let directions = parallel.then(|| [letters.right.to_string(), letters.bottom.to_string()]);
        let mode = Mode::of(&self.picture.shown()?.wanted.mode);
        let (both, top) = self.both().unzip();
        Some(Drawing {
            paints,
            _held: held,
            stereo,
            each,
            size,
            scale,
            shapes: ctx.tessellate(shapes, scale),
            textures,
            drawings,
            about: About {
                measured: self.measures_text(),
                kind: match (&self.endo, stereo) {
                    (Some(_), _) => format!("3D Endoscopy: {}", mode.hint()),
                    _ => format!("{}. {}", mode.hint(), self.side()),
                } + &match self.phase_text() {
                    Some(phase) => format!(". {phase}"),
                    None => String::new(),
                } + match stereo {
                    How::Off => "",
                    How::SideBySide => ". Stereo: left eye and right eye beside each other",
                    How::RedCyan => ". Stereo: left eye in red, right eye in green and blue",
                },
                directions,
                // Which series they are comes first, as a long text is cut.
                marks: both
                    .into_iter()
                    .chain(self.bodies_text())
                    .chain(self.surfaces_text())
                    .chain(rendering)
                    .chain(marks)
                    .collect(),
                top,
                named: patient.is_some(),
            },
        })
    }

    /// The picture for the pages for paper and e-mail, which write the names and all else
    /// beside it themselves.
    pub fn hand_on(
        &mut self,
        to: made::To,
        scale: f32,
        gfx: Option<&Arc<Gfx>>,
        services: Services,
    ) {
        let drawing = gfx.and_then(|gfx| self.drawing(gfx, scale, None));
        self.saving.said = match (drawing, self.ids) {
            (Some(drawing), Some((study, series))) => {
                made::hand_on(Made::of_volume(drawing, study, series), to, services);
                None
            }
            (None, _) => Some(Err("The picture is not finished yet.".into())),
            _ => Some(Err("The study of this volume is not known.".into())),
        };
    }

    /// Asks for a file and writes the picture of now into it.
    pub fn save_png(
        &mut self,
        drawing: Drawing,
        gfx: &Arc<Gfx>,
        services: &Services,
    ) -> Result<(), String> {
        // Made on this thread, as macOS demands, and awaited on another one.
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save the picture")
            .add_filter("PNG", &["png"])
            .set_file_name("3d-picture.png")
            .save_file();
        let dialog: Pin<Box<dyn Future<Output = _> + Send>> = Box::pin(dialog);
        let series = [self.ids.map(|i| i.1), drawing.about.top.map(|t| t.0)];
        let library = services.library.clone();
        self.save_with(gfx, services, move |gfx, _| {
            one_patient(&library, series)?;
            let Some(file) = pollster::block_on(dialog) else {
                return Ok(None);
            };
            let path = with_extension(file.path(), "png")?;
            let pixels = drawing.pixels(gfx).map_err(|e| e.to_string())?;
            write_png(&path, &pixels)?;
            Ok(Some("The picture is saved.".into()))
        })
    }

    /// Adds the picture to the study of its series.
    pub fn save_in_study(
        &mut self,
        drawing: Drawing,
        gfx: &Arc<Gfx>,
        services: &Services,
        (study, series): (StudyId, SeriesId),
    ) -> Result<(), String> {
        let (uid, number) = match self.saving.series.take() {
            Some((uid, number)) => (uid, number + 1),
            None => (new_uid()?, 1),
        };
        self.saving.series = Some((uid.clone(), number));
        let library = services.library.clone();
        self.save_with(gfx, services, move |gfx, bus| {
            let pixels = drawing.pixels(gfx).map_err(|e| e.to_string())?;
            let (bytes, of) = {
                let sources = Sources::open(&library, series, drawing.about.top)?;
                let series = Named {
                    uid: &uid,
                    number: "9300",
                    description: "3D pictures",
                };
                let bytes = capture(&sources, &pixels, &drawing.about, &series, number)?;
                (bytes, sources.study)
            };
            take_in(&library, &bytes, of)?;
            bus.send(Message::Request(Request::LibraryChanged));
            bus.send(Message::Request(Request::StudyChanged(study)));
            let text = "The picture is in the study, in the series \"3D pictures\".";
            Ok(Some(text.into()))
        })
    }

    fn save_with(
        &mut self,
        gfx: &Arc<Gfx>,
        services: &Services,
        work: impl FnOnce(&Arc<Gfx>, &Bus) -> Result<Option<String>, String> + Send + 'static,
    ) -> Result<(), String> {
        let (sender, job) = channel();
        let (gfx, wake) = (Arc::clone(gfx), Arc::clone(&self.wake));
        services.tasks.detached("3d-picture", move |bus| {
            let result = work(&gfx, bus);
            let _ = sender.send(result.map_err(|e| format!("The picture is not saved: {e}.")));
            wake();
        })?;
        self.saving.said = None;
        self.saving.job = Some(job);
        Ok(())
    }
}

impl Drop for Drawing {
    /// `epaint` takes textures that nobody has used for a mistake.
    fn drop(&mut self) {
        self.textures.iter_mut().for_each(TexturesDelta::clear);
    }
}

impl Drawing {
    /// The picture without text, or those of both eyes as they are seen. RGBA.
    fn picture(&self, format: wgpu::TextureFormat) -> Result<Vec<u8>, RenderError> {
        let all: Result<Vec<_>, _> = self
            .paints
            .iter()
            .map(|p| p.pixels(self.each, format))
            .collect();
        let mut all = all?.into_iter();
        let left = all.next().unwrap_or_default();
        let Some(right) = all.next() else {
            return Ok(left);
        };
        Ok(match self.stereo {
            How::SideBySide => {
                let row = self.each[0] as usize * 4;
                let rows = left.chunks(row).zip(right.chunks(row));
                rows.flat_map(|(l, r)| [l, r]).flatten().copied().collect()
            }
            _ => red_cyan(&left, &right),
        })
    }

    /// Only the picture, for those who write the text themselves. Waits for the adapter.
    pub fn bare(&self) -> Result<Pixels, RenderError> {
        let picture = self.picture(wgpu::TextureFormat::Rgba8Unorm)?;
        let pixels = picture.as_chunks::<4>().0.iter();
        Ok(Pixels {
            rgb: pixels.flat_map(|p| [p[0], p[1], p[2]]).collect(),
            size: self.size,
        })
    }

    /// Waits for the adapter.
    pub fn pixels(&self, gfx: &Gfx) -> Result<Pixels, RenderError> {
        let (device, queue) = (&gfx.device, &gfx.queue);
        let [width, height] = self.size;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let picture = self.picture(format)?;
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("3D picture to save"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: None,
        };
        queue.write_texture(target.as_image_copy(), &picture, layout, extent);

        // The text and the lines, as they are drawn on a screen.
        let options = egui_wgpu::RendererOptions::default();
        let mut renderer = egui_wgpu::Renderer::new(device, format, options);
        for (id, deltas) in self.textures.iter().flat_map(|t| &t.set) {
            for delta in deltas {
                renderer.update_texture(device, queue, *id, delta);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: self.size,
            pixels_per_point: self.scale,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut commands =
            renderer.update_buffers(device, queue, &mut encoder, &self.shapes, &screen);
        let view = target.create_view(&Default::default());
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("3D picture to save"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            renderer.render(&mut pass.forget_lifetime(), &self.shapes, &screen);
        }
        commands.push(encoder.finish());
        queue.submit(commands);
        let bytes = headless::read_texture(device, queue, &target)?;
        let rgb = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]]);
        Ok(Pixels {
            rgb: rgb.collect(),
            size: self.size,
        })
    }
}

/// How bright the left picture is in red, and the right one in green and blue: the same as
/// `fs_grey` in `display.wgsl`. RGBA.
fn red_cyan(left: &[u8], right: &[u8]) -> Vec<u8> {
    let grey = |p: &[u8; 4]| {
        let [r, g, b, _] = p.map(f32::from);
        (0.299 * r + 0.587 * g + 0.114 * b).round() as u8
    };
    let both = left.as_chunks::<4>().0.iter().zip(right.as_chunks::<4>().0);
    both.flat_map(|(l, r)| [grey(l), grey(r), grey(r), 255])
        .collect()
}

/// Where to write after a dialog. It has asked before it gave the name of a file that exists.
/// When the ending has to be added here, nobody was asked about that name.
pub fn with_extension(chosen: &Path, extension: &str) -> Result<PathBuf, String> {
    if chosen
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    {
        return Ok(chosen.to_owned());
    }
    let mut name = chosen.as_os_str().to_owned();
    name.push(".");
    name.push(extension);
    let path = PathBuf::from(name);
    match path.try_exists() {
        Ok(false) => Ok(path),
        _ => Err(format!(
            "there is a file with this name that ends in .{extension} already. Choose another name"
        )),
    }
}

pub fn write_png(path: &Path, pixels: &Pixels) -> Result<(), String> {
    write_beside(path, |out| {
        let write = || -> Result<(), png::EncodingError> {
            let mut encoder = png::Encoder::new(out, pixels.size[0], pixels.size[1]);
            encoder.set_color(png::ColorType::Rgb);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&pixels.rgb)?;
            writer.finish()
        };
        write().map_err(|e| match e {
            png::EncodingError::IoError(e) => e,
            e => std::io::Error::other(e.to_string()),
        })
    })
}

/// First beside it, so that a file is there as a whole or not at all.
pub fn write_beside(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> std::io::Result<()>,
) -> Result<(), String> {
    let part = path.with_file_name(format!(".picture-{}.part", new_uid()?));
    let write = || -> std::io::Result<()> {
        let mut out = std::io::BufWriter::new(std::fs::File::create_new(&part)?);
        write(&mut out)?;
        out.flush()?;
        drop(out);
        std::fs::rename(&part, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&part);
        // Without the path, which may have a name in it.
        match e.kind() {
            std::io::ErrorKind::Other => e.to_string(),
            kind => format!("the file cannot be written: {kind}"),
        }
    })
}

pub fn new_uid() -> Result<String, String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "the system gave no random numbers")?;
    // Marked as a random UUID, as PS3.5 B.2 asks.
    bytes[6] = bytes[6] & 0x0F | 0x40;
    bytes[8] = bytes[8] & 0x3F | 0x80;
    Ok(format!("2.25.{}", u128::from_be_bytes(bytes)))
}

/// Of the patient and the study, as they are in the images. Those of the first list have to be
/// there, even without a value.
const REQUIRED: [(Tag, VR); 9] = [
    (tags::PATIENT_NAME, VR::PN),
    (tags::PATIENT_ID, VR::LO),
    (tags::PATIENT_BIRTH_DATE, VR::DA),
    (tags::PATIENT_SEX, VR::CS),
    (tags::STUDY_DATE, VR::DA),
    (tags::STUDY_TIME, VR::TM),
    (tags::REFERRING_PHYSICIAN_NAME, VR::PN),
    (tags::STUDY_ID, VR::SH),
    (tags::ACCESSION_NUMBER, VR::SH),
];
const OPTIONAL: [(Tag, VR); 4] = [
    (tags::ISSUER_OF_PATIENT_ID, VR::LO),
    (tags::PATIENT_AGE, VR::AS),
    (tags::STUDY_DESCRIPTION, VR::LO),
    (tags::TIMEZONE_OFFSET_FROM_UTC, VR::SH),
];

/// What a derived file says about itself, apart from its pixels.
pub struct Words<'a> {
    /// The Series Instance UID.
    pub series: &'a str,
    pub series_number: &'a str,
    /// At most 64 letters are kept.
    pub description: &'a str,
    pub number: u32,
    pub image_type: &'a str,
    pub modality: &'a str,
    pub photometric: &'a str,
    pub derivation: &'a str,
    /// Names are in the pixels.
    pub named: bool,
}

/// At most so many letters, without a part of one.
fn cut(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

/// A Secondary Capture object for the study of `source` with everything but the pixels and what
/// describes them, and its UID.
pub fn begin(source: &DicomFile, words: &Words) -> Result<(InMemDicomObject, String), String> {
    let study = source.metadata().study_instance_uid.clone();
    let study = study.ok_or("the study has no Study Instance UID")?;
    let text = |tag: Tag| text_of(source, tag);
    let mut obj = InMemDicomObject::new_empty();
    let mut put = |tag: Tag, vr: VR, value: PrimitiveValue| {
        obj.put(DataElement::new(tag, vr, value));
    };
    put(tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192".into());
    for (tag, vr) in REQUIRED {
        put(tag, vr, text(tag).map_or(PrimitiveValue::Empty, Into::into));
    }
    for (tag, vr) in OPTIONAL {
        if let Some(value) = text(tag) {
            put(tag, vr, value.into());
        }
    }
    let now = chrono::Local::now();
    let (date, time) = (
        now.format("%Y%m%d").to_string(),
        now.format("%H%M%S").to_string(),
    );
    let instance = new_uid()?;
    let (description, derivation) = (cut(words.description, 64), cut(words.derivation, 1024));
    let all: [(Tag, VR, &str); 22] = [
        (tags::SOP_CLASS_UID, VR::UI, SECONDARY_CAPTURE),
        (tags::SOP_INSTANCE_UID, VR::UI, &instance),
        (tags::STUDY_INSTANCE_UID, VR::UI, &study),
        (tags::SERIES_INSTANCE_UID, VR::UI, words.series),
        (tags::IMAGE_TYPE, VR::CS, words.image_type),
        (tags::CONVERSION_TYPE, VR::CS, "WSD"),
        (tags::MODALITY, VR::CS, words.modality),
        (tags::SERIES_DESCRIPTION, VR::LO, &description),
        (tags::DERIVATION_DESCRIPTION, VR::ST, &derivation),
        (tags::INSTANCE_CREATION_DATE, VR::DA, &date),
        (tags::INSTANCE_CREATION_TIME, VR::TM, &time),
        (tags::SERIES_DATE, VR::DA, &date),
        (tags::SERIES_TIME, VR::TM, &time),
        (tags::CONTENT_DATE, VR::DA, &date),
        (tags::CONTENT_TIME, VR::TM, &time),
        (tags::DATE_OF_SECONDARY_CAPTURE, VR::DA, &date),
        (tags::TIME_OF_SECONDARY_CAPTURE, VR::TM, &time),
        (tags::PHOTOMETRIC_INTERPRETATION, VR::CS, words.photometric),
        (tags::SERIES_NUMBER, VR::IS, words.series_number),
        (tags::LATERALITY, VR::CS, ""),
        (tags::MANUFACTURER, VR::LO, "Viewer"),
        (
            tags::SECONDARY_CAPTURE_DEVICE_SOFTWARE_VERSIONS,
            VR::LO,
            env!("CARGO_PKG_VERSION"),
        ),
    ];
    for (tag, vr, value) in all {
        put(tag, vr, value.into());
    }
    put(
        tags::INSTANCE_NUMBER,
        VR::IS,
        words.number.to_string().into(),
    );
    if sides_are_unknown(source) {
        let value = reference_indicator(source);
        put(tags::POSITION_REFERENCE_INDICATOR, VR::LO, value);
    }
    // A picture of images that have lost something has lost it too.
    if text(tags::LOSSY_IMAGE_COMPRESSION).as_deref() == Some("01") {
        put(tags::LOSSY_IMAGE_COMPRESSION, VR::CS, "01".into());
    }
    if let Some(side) = text(tags::LATERALITY) {
        put(tags::LATERALITY, VR::CS, side.into());
    }
    if let Some(side) = image_laterality(source) {
        put(tags::IMAGE_LATERALITY, VR::CS, side.into());
    }
    let stated = text(tags::BURNED_IN_ANNOTATION);
    // "NO" is only for those who have asked all images that the new one is made of.
    let named = words.named || stated.as_deref() == Some("YES");
    put_named(&mut obj, named.then_some("YES"));
    Ok((obj, instance))
}

/// `None` also for one without letters.
pub fn text_of(file: &DicomFile, tag: Tag) -> Option<String> {
    text_in(file.data_set(), tag)
}

fn text_in(obj: &InMemDicomObject, tag: Tag) -> Option<String> {
    let value = obj.get(tag)?.to_str().ok()?;
    let value = value.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!value.is_empty()).then(|| value.to_owned())
}

/// Burned In Annotation of an image that is made of others. "NO" only where all of them say so:
/// where nothing is said, nobody has looked.
pub fn names_in_pixels<'a>(stated: impl Iterator<Item = Option<&'a str>>) -> Option<&'static str> {
    let mut all = Some("NO");
    for one in stated {
        match one {
            Some("YES") => return Some("YES"),
            Some("NO") => {}
            _ => all = None,
        }
    }
    all
}

pub fn put_named(obj: &mut InMemDicomObject, named: Option<&str>) {
    let tag = tags::BURNED_IN_ANNOTATION;
    match named {
        Some(named) => {
            obj.put(DataElement::new(tag, VR::CS, PrimitiveValue::from(named)));
        }
        None => {
            obj.remove_element(tag);
        }
    }
}

/// The side of a paired part of the body. Files with several frames have it beside each of
/// them; it counts when it is the same for all.
fn image_laterality(source: &DicomFile) -> Option<String> {
    let root = source.data_set();
    if let Some(side) = text_in(root, tags::IMAGE_LATERALITY) {
        return Some(side);
    }
    let items = |obj: &InMemDicomObject, tag: Tag| -> Vec<InMemDicomObject> {
        let items = obj.get(tag).and_then(|e| e.items());
        items.map(<[_]>::to_vec).unwrap_or_default()
    };
    let mut sides = [
        tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
        tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
    ]
    .into_iter()
    .flat_map(|groups| items(root, groups))
    .flat_map(|group| items(&group, tags::FRAME_ANATOMY_SEQUENCE))
    .filter_map(|anatomy| text_in(&anatomy, tags::FRAME_LATERALITY));
    let first = sides.next()?;
    sides.all(|s| s == first).then_some(first)
}

/// Which way the rows and columns point, for a file whose pixels lie as in the source. All files
/// that are made of one image have them so, also when the view is turned.
pub fn patient_orientation(source: &DicomFile, frame: u32) -> PrimitiveValue {
    let stated = text_of(source, tags::PATIENT_ORIENTATION).or_else(|| {
        match source.frame_info(frame).ok()?.sides? {
            ImageSides::Letters(letters) => Some(letters.join("\\")),
            ImageSides::Vectors(_) => None,
        }
    });
    let Some(stated) = stated else {
        return PrimitiveValue::Empty;
    };
    PrimitiveValue::Strs(stated.split('\\').map(|s| s.trim().to_owned()).collect())
}

/// What a derived file has to say about the place of its pixels: nothing, or that the sides of
/// the patient are not known, as the source does.
pub fn reference_indicator(source: &DicomFile) -> PrimitiveValue {
    match sides_are_unknown(source) {
        true => SIDES_UNKNOWN.into(),
        false => PrimitiveValue::Empty,
    }
}

/// Fails where a derived file lacks something that PS3.3 asks of a Secondary Capture image: a
/// value for type 1, the element for type 2.
#[cfg(test)]
pub fn is_complete(file: &DicomFile) {
    let has = |tag: Tag| file.data_set().get(tag).is_some();
    let value = |tag: Tag| {
        let element = file.data_set().get(tag);
        element.is_some_and(|e| {
            e.to_str()
                .is_ok_and(|v| !v.trim_matches(['\0', ' ']).is_empty())
        })
    };
    for tag in [
        tags::SOP_CLASS_UID,
        tags::SOP_INSTANCE_UID,
        tags::STUDY_INSTANCE_UID,
        tags::SERIES_INSTANCE_UID,
        tags::MODALITY,
        tags::CONVERSION_TYPE,
        tags::IMAGE_TYPE,
        tags::SAMPLES_PER_PIXEL,
        tags::PHOTOMETRIC_INTERPRETATION,
        tags::ROWS,
        tags::COLUMNS,
        tags::BITS_ALLOCATED,
        tags::BITS_STORED,
        tags::HIGH_BIT,
        tags::PIXEL_REPRESENTATION,
    ] {
        assert!(value(tag), "{tag} has no value");
    }
    let mut there: Vec<Tag> = REQUIRED.iter().map(|r| r.0).collect();
    there.extend([
        tags::SERIES_NUMBER,
        tags::INSTANCE_NUMBER,
        tags::LATERALITY,
        tags::MANUFACTURER,
    ]);
    let needs = |tag, more: &[Tag]| if has(tag) { more.to_vec() } else { Vec::new() };
    there.extend(needs(
        tags::RESCALE_INTERCEPT,
        &[tags::RESCALE_SLOPE, tags::RESCALE_TYPE],
    ));
    there.extend(needs(tags::WINDOW_CENTER, &[tags::WINDOW_WIDTH]));
    there.extend(needs(
        tags::IMAGE_POSITION_PATIENT,
        &[
            tags::IMAGE_ORIENTATION_PATIENT,
            tags::PIXEL_SPACING,
            tags::SLICE_THICKNESS,
            tags::FRAME_OF_REFERENCE_UID,
            tags::POSITION_REFERENCE_INDICATOR,
        ],
    ));
    if !has(tags::IMAGE_POSITION_PATIENT) {
        there.push(tags::PATIENT_ORIENTATION);
    }
    if file
        .data_set()
        .get(tags::SAMPLES_PER_PIXEL)
        .unwrap()
        .to_int::<u16>()
        .unwrap()
        > 1
    {
        there.push(tags::PLANAR_CONFIGURATION);
    }
    for tag in there {
        assert!(has(tag), "{tag} is missing");
    }
}

/// The object as a file.
pub fn finish(obj: InMemDicomObject, instance: &str) -> Result<Vec<u8>, String> {
    let meta = FileMetaTableBuilder::new()
        .media_storage_sop_class_uid(SECONDARY_CAPTURE)
        .media_storage_sop_instance_uid(instance)
        .implementation_class_uid(IMPLEMENTATION)
        .implementation_version_name("VIEWER_3D_1")
        .transfer_syntax(EXPLICIT_LITTLE_ENDIAN);
    let file = obj.with_meta(meta).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.write_all(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// The series that a picture goes into.
pub struct Named<'a> {
    pub uid: &'a str,
    pub number: &'a str,
    pub description: &'a str,
}

/// Pictures that become a series when all of them are there. Until then they are files in a
/// folder, which goes with this.
pub struct Series {
    folder: PathBuf,
    uid: String,
    description: &'static str,
    files: Vec<PathBuf>,
}

/// Takes away what a run of the program that ended too soon has left.
pub fn forget_old(library: &Library) {
    let _ = std::fs::remove_dir_all(library.root().join(FOLDER));
}

fn not_written(e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull => "the disk is full".to_owned(),
        kind => format!("the file cannot be written: {kind}"),
    }
}

impl Series {
    pub fn new(library: &Library, description: &'static str) -> Result<Self, String> {
        let uid = new_uid()?;
        let folder = library.root().join(FOLDER).join(&uid);
        std::fs::create_dir_all(&folder).map_err(not_written)?;
        Ok(Self {
            folder,
            uid,
            description,
            files: Vec::new(),
        })
    }

    pub fn add(&mut self, sources: &Sources, pixels: &Pixels, about: &About) -> Result<(), String> {
        let number = self.files.len() as u32 + 1;
        let series = Named {
            uid: &self.uid,
            number: "9301",
            description: self.description,
        };
        let bytes = capture(sources, pixels, about, &series, number)?;
        let path = self.folder.join(format!("{number:05}.dcm"));
        std::fs::write(&path, bytes).map_err(not_written)?;
        self.files.push(path);
        Ok(())
    }

    pub fn take_in(self, library: &Library, study: StudyId) -> Result<(), String> {
        let all = self.files.len();
        for (i, path) in self.files.iter().enumerate() {
            take_file(library, path, study).map_err(|e| match i {
                0 => e,
                _ => format!("only {i} of {all} images are in the study: {e}"),
            })?;
        }
        Ok(())
    }
}

impl Drop for Series {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A Secondary Capture file for the study of the series. It has no pixel spacing, so that no
/// program offers to measure in it: a length in a projection is not one in the patient.
pub fn capture(
    sources: &Sources,
    pixels: &Pixels,
    about: &About,
    series: &Named,
    number: u32,
) -> Result<Vec<u8>, String> {
    let mut derivation = format!("{} of a volume made of the images.", about.kind);
    for mark in about.marks.iter().chain(&about.measured) {
        derivation += &format!(" {mark}.");
    }
    let words = Words {
        series: series.uid,
        series_number: series.number,
        description: series.description,
        number,
        image_type: "DERIVED\\SECONDARY",
        modality: "OT",
        photometric: "RGB",
        derivation: &derivation,
        named: about.named,
    };
    let (mut obj, instance) = begin(&sources.base, &words)?;
    if let Some(top) = &sources.top {
        add_top(&mut obj, &sources.base, top);
    }
    let mut put = |tag: Tag, vr: VR, value: PrimitiveValue| {
        obj.put(DataElement::new(tag, vr, value));
    };
    let directions = match &about.directions {
        Some([right, down]) => format!("{right}\\{down}").into(),
        None => PrimitiveValue::Empty,
    };
    put(tags::PATIENT_ORIENTATION, VR::CS, directions);
    let [width, height] = pixels.size.map(u16::try_from);
    let (Ok(width), Ok(height)) = (width, height) else {
        return Err("the picture is too large".into());
    };
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 3),
        (tags::PLANAR_CONFIGURATION, 0),
        (tags::ROWS, height),
        (tags::COLUMNS, width),
        (tags::BITS_ALLOCATED, 8),
        (tags::BITS_STORED, 8),
        (tags::HIGH_BIT, 7),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        put(tag, VR::US, value.into());
    }
    let mut bytes = pixels.rgb.clone();
    // Values have an even length.
    bytes.resize(bytes.len().next_multiple_of(2), 0);
    put(tags::PIXEL_DATA, VR::OB, PrimitiveValue::from(bytes));
    finish(obj, &instance)
}

/// Gives the file to the library, see [`take_file`].
pub fn take_in(library: &Library, bytes: &[u8], study: StudyId) -> Result<(), String> {
    let folder = library.root().join(FOLDER);
    std::fs::create_dir_all(&folder).map_err(not_written)?;
    let path = folder.join(format!("{}.dcm", new_uid()?));
    let written = std::fs::write(&path, bytes).map_err(not_written);
    let result = written.and_then(|()| take_file(library, &path, study));
    if result.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    result
}

/// The same for one that is written. The library moves it. The study is the one that the
/// source image itself belongs to, and not one that it was merged into.
pub fn take_file(library: &Library, path: &Path, study: StudyId) -> Result<(), String> {
    take_image(library, path, study).map(|_| ())
}

/// The same, and says which image it is now.
pub fn take_image(library: &Library, path: &Path, study: StudyId) -> Result<ImageId, String> {
    let received = library.import_received(path).map_err(|e| e.to_string());
    match received? {
        Received::Imported {
            study: there,
            image,
        } if there == study => Ok(image),
        Received::Imported { .. } => {
            Err("the library has put it into another study, because the patient differs".into())
        }
        Received::Quarantined(problem) => Err(problem.to_string()),
        _ => Err("the library did not take it".into()),
    }
}
