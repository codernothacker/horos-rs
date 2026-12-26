//! Steps for pictures, documents and volumes that are no DICOM files. They are made here: a
//! head with its nose in front and a ball at its right side, so that the pictures show whether
//! the sides are right. Data for the studies that are there: `examples/make_test_data/body.rs`.

use super::base::ShowTab;
use super::browser::{Do, idle};
use super::data::{File, Size, Yes, one_more};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::browser::View;
use crate::browser::formats::FormatsDialog;
use crate::feature::{Command, FeatureTab, Kind, Request};

use eframe::egui;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use viewer_engine::Command as Move;
use viewer_formats::PlaceFrom;
use viewer_library::{SeriesRow, StudyRow};

type Begin = fn(&mut App) -> Result<(), String>;
type End = fn(&mut App) -> Result<Option<String>, String>;

const NAME: &str = "Example^Brought Along";

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    vec![
        Box::new(Files(None)),
        Box::new(File("files", open_files, is_settled)),
        size(2752.0),
        size(1600.0),
        size(1000.0),
        step("typed", typed, is_settled),
        step(
            "page-of-a-tiff",
            |app| show(app, "pages.tif", 1),
            is_settled,
        ),
        step("no-picture", |app| show(app, "broken.png", 0), is_settled),
        step("document", |app| show(app, "letter.pdf", 0), is_settled),
        step("volume", |app| show(app, "head.nii", 45), is_settled),
        size(1600.0),
        size(1000.0),
        Box::new(Yes("imported", one_more)),
        step("in-library", |app| find(app, "BA-1"), one),
        size(1600.0),
        Box::new(Open("page-in-viewer", "Visit (from TIFF, JPEG)", 1, false)),
        Box::new(Open("volume-in-viewer", "Visit (from NIfTI)", 45, false)),
        size(1000.0),
        size(1600.0),
        Box::new(Back),
        Box::new(ShowTab::new(
            "volume-in-mpr",
            FeatureTab(Kind::Mpr, 1),
            |app| {
                let (_, series) = made(app, "Visit (from NIfTI)")?;
                Ok(Request::To(Kind::Mpr, Command::OpenSeries(series.id)))
            },
        )),
        Box::new(ShowTab::new(
            "document-in-library",
            FeatureTab(Kind::Report, 1),
            |app| {
                let (study, _) = made(app, "Visit (from PDF)")?;
                Ok(Request::To(Kind::Report, Command::Reports(study.id)))
            },
        )),
        Box::new(Back),
        Box::new(File("for-the-selected-study", open_second, is_settled)),
        step("two-positions", to_selected, is_settled),
        size(1000.0),
        step("the-other-position", other_position, is_settled),
        Box::new(Yes("added", added)),
        Box::new(File("folder-with-others", open_folder, left_out)),
        size(1600.0),
        step("form-for-them", say_whose, is_settled),
    ]
}

/// The table, while the files are made on another thread: on a disk with much work that takes
/// seconds, and no frame of the program has to wait for it.
struct Files(Option<JoinHandle<Result<(), String>>>);

impl Step for Files {
    fn name(&self) -> String {
        "table".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let dir = stage.dir.clone();
        self.0 = Some(std::thread::spawn(move || {
            make(&dir).map_err(|e| format!("the files: {e}"))
        }));
        table(app)
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        if self.0.as_ref().is_some_and(|made| !made.is_finished()) {
            return Ok(false);
        }
        if let Some(made) = self.0.take() {
            made.join().map_err(|_| "the files were not made")??;
        }
        Ok(idle(app)?.is_some())
    }
}

/// A series that was made, in the viewer, and one of its images.
struct Open(&'static str, &'static str, usize, bool);

impl Step for Open {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let (study, series) = made(app, self.1)?;
        let view = app.open(study.id, Some(series.id));
        stage.view = Some(view.ok_or("the study did not open")?);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) {
            return Ok(false);
        }
        if !self.3 {
            self.3 = true;
            stage.view_mut(app)?.apply(Move::GoTo(self.2));
            return Ok(false);
        }
        Ok(true)
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        app.report = None;
        Ok(())
    }
}

/// To the list, away from the viewer.
struct Back;

impl Step for Back {
    fn name(&self) -> String {
        "back".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.view = None;
        app.show_studies();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(idle(app)?.is_some())
    }
}

fn made(app: &App, description: &str) -> Result<(StudyRow, SeriesRow), String> {
    let total = app.browser.total().unwrap_or(0);
    let mut rows = (0..total).filter_map(|i| app.browser.row(i));
    let row = rows.find(|r| r.patient_name == NAME);
    let row = row.ok_or("the new study is missing")?.clone();
    let library = app.library().ok_or("the library is not open")?;
    let all = library.series(row.id).map_err(|e| e.to_string())?;
    let series = all.into_iter().find(|s| s.description == description);
    Ok((row, series.ok_or(format!("{description} is missing"))?))
}

fn table(app: &mut App) -> Result<(), String> {
    app.settings_mut().browser.view = View::Table;
    Ok(())
}

fn find(app: &mut App, text: &str) -> Result<(), String> {
    app.browser.search(text);
    Ok(())
}

fn one(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    Ok(ready.filter(|_| app.browser.total() == Some(1)))
}

fn dialog(app: &mut App) -> Result<&mut FormatsDialog, String> {
    app.browser
        .formats_dialog()
        .ok_or("the form is not open".into())
}

fn is_settled(app: &mut App) -> Result<Option<String>, String> {
    dialog(app)?;
    Ok(app.browser.formats_settled().then(String::new))
}

fn show(app: &mut App, name: &str, image: u64) -> Result<(), String> {
    match dialog(app)?.show(name, image) {
        true => Ok(()),
        false => Err(format!("{name} is not in the list")),
    }
}

fn typed(app: &mut App) -> Result<(), String> {
    let form = dialog(app)?;
    form.name = NAME.into();
    form.id = "BA-1".into();
    form.birth_date = "1961-05-17".into();
    form.sex = "F";
    form.study = "Files from another clinic".into();
    form.date = "2024-11-05".into();
    form.modality = "MR";
    form.series = "Visit".into();
    show(app, "photo 2.jpg", 0)
}

const FILES: [&str; 6] = [
    "photo 2.jpg",
    "photo 10.jpg",
    "pages.tif",
    "letter.pdf",
    "broken.png",
    "head.nii",
];

/// All files that this part opens.
fn make(dir: &Path) -> Result<(), String> {
    let write = |path: PathBuf, bytes: &[u8]| {
        let folder = path.parent().unwrap_or(dir);
        let made = std::fs::create_dir_all(folder);
        made.and_then(|()| std::fs::write(&path, bytes))
            .map_err(|e| e.to_string())
    };
    let bytes = [
        photo(640, 420)?,
        photo(300, 500)?,
        tiff(3),
        pdf(),
        b"no picture".into(),
        nifti([1.0; 3], false),
    ];
    for (name, bytes) in FILES.iter().zip(&bytes) {
        write(dir.join("formats").join(name), bytes)?;
        if !["pages.tif", "broken.png"].contains(name) {
            write(dir.join("folder").join(name), bytes)?;
        }
    }
    let second = dir.join("formats/second.nii");
    write(second, &nifti([0.9, 1.1, 1.0], true))
}

fn open_files(app: &mut App, dir: &Path) -> Result<(), String> {
    let folder = dir.join("formats");
    let paths = FILES.iter().map(|name| folder.join(name));
    app.browser.open_formats(paths.collect());
    Ok(())
}

/// Another volume, for the study that was made of the first one.
fn open_second(app: &mut App, dir: &Path) -> Result<(), String> {
    let study = made(app, "Visit (from NIfTI)")?.0.id;
    app.browser.select(0, study);
    let path = dir.join("formats/second.nii");
    app.browser.open_formats(vec![path]);
    Ok(())
}

/// A folder with one image that is known already, pictures and a document.
fn open_folder(app: &mut App, dir: &Path) -> Result<(), String> {
    let folder = dir.join("folder");
    app.report = None;
    app.import(vec![folder]);
    Ok(())
}

fn left_out(app: &mut App) -> Result<Option<String>, String> {
    let Some(report) = &app.report else {
        return Ok(None);
    };
    let text = report.others.text().unwrap_or_default();
    match text.as_str() {
        "2 pictures, 1 PDF, 1 NIfTI volume" => Ok(Some(text)),
        other => Err(format!("left out: {other}")),
    }
}

fn say_whose(app: &mut App) -> Result<(), String> {
    let report = app.report.as_mut().ok_or("no report")?;
    let paths = report.take_others();
    app.report = None;
    app.browser.open_formats(paths);
    Ok(())
}

fn to_selected(app: &mut App) -> Result<(), String> {
    dialog(app)?.add_to_selected();
    show(app, "second.nii", 45)
}

fn other_position(app: &mut App) -> Result<(), String> {
    dialog(app)?.take_place(PlaceFrom::Sform);
    Ok(())
}

fn added(app: &mut App) -> Result<Option<String>, String> {
    if let Some(e) = app.browser.trouble() {
        return Err(e.to_owned());
    }
    let ready = idle(app)?.filter(|_| app.importing().is_none() && !app.browser.asks());
    let row = app.browser.row(0).ok_or("the study is gone")?;
    match (ready, app.browser.total()) {
        (Some(_), Some(more)) if more != 1 => Err(format!("{more} studies")),
        // Pictures of three sizes, a document, and the two volumes.
        (ready, _) => Ok(ready.filter(|_| row.series_count == 6)),
    }
}

// Files

/// Red at the left, blue at the right, brighter to the top, and a white square in the left
/// upper corner.
fn photo(width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut rgb = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let light = (255 - y * 200 / height) as u8;
            let corner = (20..60).contains(&x) && (20..60).contains(&y);
            rgb.extend(match corner {
                true => [255; 3],
                false if x < width / 2 => [light, 40, 40],
                false => [40, 40, light],
            });
        }
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// So many pages with as many bars as the number of the page.
fn tiff(pages: u32) -> Vec<u8> {
    const SIDE: u32 = 200;
    let mut out = b"II\x2A\0".to_vec();
    for page in 1..=pages {
        // The place of this page: behind its pixels.
        let pixels = out.len() as u32 + 4;
        out.extend((pixels + SIDE * SIDE).to_le_bytes());
        for y in 0..SIDE {
            let bar = y / 25 % 2 == 1 && y / 50 < page;
            out.extend((0..SIDE).map(|x| if bar && x < 150 { 230 } else { x as u8 / 4 }));
        }
        let tags = [
            (256_u16, SIDE),
            (257, SIDE),
            (258, 8),
            (259, 1),
            (262, 1),
            (273, pixels),
            (277, 1),
            (278, SIDE),
            (279, SIDE * SIDE),
        ];
        out.extend((tags.len() as u16).to_le_bytes());
        for (tag, value) in tags {
            out.extend(tag.to_le_bytes());
            out.extend(4_u16.to_le_bytes());
            out.extend(1_u32.to_le_bytes());
            out.extend(value.to_le_bytes());
        }
    }
    out.extend([0; 4]);
    out
}

fn pdf() -> Vec<u8> {
    let text = "BT /F 24 Tf 60 760 Td (A letter from another clinic) Tj ET";
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R\
         /Resources<</Font<</F 5 0 R>>>>>>"
            .to_owned(),
        format!("<</Length {}>>stream\n{text}\nendstream", text.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_owned(),
    ];
    let mut out = "%PDF-1.4\n".to_owned();
    let mut table = "xref\n0 6\n0000000000 65535 f \n".to_owned();
    for (i, object) in objects.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("{table}trailer<</Size 6/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n");
    out.into_bytes()
}

/// 90 × 110 × 80 voxels of 2 mm times `stretch`: a head, with its nose in front, and a bright
/// ball at its right side. With another position too, when `two` is true.
fn nifti(stretch: [f64; 3], two: bool) -> Vec<u8> {
    const SIZE: [usize; 3] = [90, 110, 80];
    let mut h = [0_u8; 352];
    fn put(h: &mut [u8], at: usize, bytes: &[u8]) {
        h[at..at + bytes.len()].copy_from_slice(bytes);
    }
    let floats = |h: &mut [u8], at: usize, all: &[f64]| {
        for (i, v) in all.iter().enumerate() {
            put(h, at + 4 * i, &(*v as f32).to_le_bytes());
        }
    };
    put(&mut h, 0, &348_i32.to_le_bytes());
    for (i, n) in [3, SIZE[0], SIZE[1], SIZE[2], 1, 1, 1, 1]
        .into_iter()
        .enumerate()
    {
        put(&mut h, 40 + 2 * i, &(n as i16).to_le_bytes());
    }
    // 16 bits with a sign, millimetres.
    put(&mut h, 70, &4_i16.to_le_bytes());
    put(&mut h, 72, &16_i16.to_le_bytes());
    h[123] = 2;
    let step = stretch.map(|s| s * 2.0);
    floats(&mut h, 76, &[1.0, step[0], step[1], step[2]]);
    floats(&mut h, 108, &[352.0, 1.0, 0.0]);
    let from: [f64; 3] = std::array::from_fn(|i| -step[i] * SIZE[i] as f64 / 2.0);
    put(&mut h, 252, &1_i16.to_le_bytes());
    floats(&mut h, 268, &from);
    if two {
        // Turned by about 10 degrees around the axis to the head.
        let (sin, cos) = (0.173_648, 0.984_808);
        put(&mut h, 254, &4_i16.to_le_bytes());
        floats(&mut h, 280, &[step[0] * cos, -step[1] * sin, 0.0, from[0]]);
        floats(&mut h, 296, &[step[0] * sin, step[1] * cos, 0.0, from[1]]);
        floats(&mut h, 312, &[0.0, 0.0, step[2], from[2]]);
    }
    put(&mut h, 344, b"n+1\0");
    let mut out = h.to_vec();
    for z in 0..SIZE[2] {
        for y in 0..SIZE[1] {
            for x in 0..SIZE[0] {
                // Millimetres to the right, the front and the head.
                let [r, a, s] =
                    [(x, 0), (y, 1), (z, 2)].map(|(n, i)| (n as f64 - SIZE[i] as f64 / 2.0) * 2.0);
                let within = |c: [f64; 3], size: [f64; 3]| {
                    let far = [r - c[0], a - c[1], s - c[2]];
                    (0..3).map(|i| (far[i] / size[i]).powi(2)).sum::<f64>() < 1.0
                };
                let value: i16 = match () {
                    _ if within([40.0, 0.0, 20.0], [12.0; 3]) => 1000,
                    _ if within([0.0; 3], [58.0, 76.0, 66.0]) => 400 + (r as i16 + 60),
                    _ if within([0.0; 3], [66.0, 84.0, 74.0]) => 800,
                    _ if within([0.0, 86.0, -10.0], [10.0, 16.0, 16.0]) => 600,
                    _ => 0,
                };
                out.extend(value.to_le_bytes());
            }
        }
    }
    out
}
