//! Steps for what changes how studies and files are kept, and for the other ways into the
//! library: merging, raw data, a web address, files with albums, and compressing. Data:
//! `examples/make_test_data/body.rs`, and files that are made here.

use super::browser::{Begin, Do, End, idle};
use super::pacs::with;
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::browser::dialog::press;
use crate::browser::{View, incoming};
use crate::feature::{Command, Kind, Request};
use eframe::egui::{self, ViewportCommand, ViewportId, vec2};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use viewer_dicom_core::{RawAbout, RawFormat, RawKind, raw_to_dicom};
use viewer_media::Recode;

/// Studies in the list before the step.
static BEFORE: AtomicU32 = AtomicU32::new(0);

/// Of the raw file: 16-bit numbers with the high byte first, behind a header.
const RAW: RawFormat = RawFormat {
    width: 200,
    height: 160,
    frames: 40,
    kind: RawKind::I16,
    big_endian: true,
    offset: 352,
    spacing: Some([0.8, 0.8]),
    distance: Some(1.6),
};

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    let yes = |name, end| -> Box<dyn Step> { Box::new(Yes(name, end)) };
    let with = |name, begin, end| -> Box<dyn Step> { Box::new(File(name, begin, end)) };
    vec![
        step("patients", patients, large_picture),
        // Raw data. The widths go from wide to narrow, so that what follows is judged in a window
        // that a computer without a graphics card can paint in time.
        with("raw-first-guess", open_raw, raw_is_seen),
        step("raw-sizes", raw_sizes, raw_is_seen),
        size(2752.0),
        size(1600.0),
        size(1000.0),
        yes("raw-imported", one_more),
        step("raw-in-library", |app| find(app, "RD0001"), one),
        // A web address
        step("everybody", |app| find(app, ""), large_picture),
        with("url", open_url, idle),
        yes("url-not-protected", idle),
        size(1600.0),
        size(1000.0),
        yes("url-imported", one_more),
        // Merging
        step("two-patients", two_patients, large_picture),
        step("merge", ask_merge, idle),
        size(2752.0),
        size(1600.0),
        size(1000.0),
        step("merge-decided", agree, idle),
        yes("merged", is_merged),
        step("merged-table", table, idle),
        step("merged-to-send", send_merged, send_asks),
        size(1600.0),
        size(1000.0),
        step("merged-not-sent", close_send, idle),
        step("merged-studies", show_merged, idle),
        size(1600.0),
        size(1000.0),
        step("taken-apart", take_apart, is_apart),
        // Compressing
        step("one-study", first_study, large_picture),
        step("compress", |app| pack(app, Recode::Compress), idle),
        yes("compressed", packed),
        step("compressed-picture", close, large_picture),
        step("decompress", |app| pack(app, Recode::Decompress), idle),
        size(1600.0),
        size(1000.0),
        yes("decompressed", packed),
        step("decompressed-closed", close, large_picture),
        // Albums
        step("default-albums", default_albums, idle),
        with("albums-saved", save_albums, saved),
        step("album-deleted", delete_album, idle),
        with("albums-to-import", import_albums, asks),
        size(2752.0),
        size(1600.0),
        size(1000.0),
        yes("albums-imported", album_is_back),
        step("drawer", drawer, large_picture),
    ]
}

/// The width of the main window. A small screen may not have room for the widest one.
pub(super) struct Size(pub f32);

impl Step for Size {
    fn resizes(&self) -> bool {
        true
    }

    fn name(&self) -> String {
        format!("width-{:.0}", self.0)
    }

    /// Everything is made anew in another size, here without a graphics card.
    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let height = if self.0 > 1500.0 { 960.0 } else { 700.0 };
        let size = ViewportCommand::InnerSize(vec2(self.0, height));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, size);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let width = app.width_in_points();
        stage.note = Some(format!("{width:.0} points wide"));
        let there = (width - self.0).abs() < 40.0 || (self.0 > 2000.0 && width > 1700.0);
        Ok(there && idle(app)?.is_some())
    }
}

/// The button of the open dialog that does what it is about.
pub(super) struct Yes(pub &'static str, pub End);

impl Step for Yes {
    fn name(&self) -> String {
        self.0.into()
    }

    fn limit(&self) -> Duration {
        Duration::from_secs(180)
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        if !app.browser.asks() {
            return Err("no question is open".into());
        }
        BEFORE.store(app.browser.total().unwrap_or(0), Ordering::Relaxed);
        press(ctx);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let done = (self.1)(app)?;
        let ready = done.is_some();
        stage.note = done.or(stage.note.take());
        Ok(ready)
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        app.report = None;
        app.browser.close_notes();
        Ok(())
    }
}

/// As [`Do`], with the folder of the flow for a file.
pub(super) struct File(
    pub &'static str,
    pub fn(&mut App, &Path) -> Result<(), String>,
    pub End,
);

impl Step for File {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.1)(app, &stage.dir)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let done = (self.2)(app)?;
        let ready = done.is_some();
        stage.note = done.or(stage.note.take());
        Ok(ready)
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        app.browser.close_notes();
        Ok(())
    }
}

fn patients(app: &mut App) -> Result<(), String> {
    app.settings_mut().browser.view = View::Patients;
    Ok(())
}

fn table(app: &mut App) -> Result<(), String> {
    app.settings_mut().browser.view = View::Table;
    Ok(())
}

fn find(app: &mut App, text: &str) -> Result<(), String> {
    app.browser.search(text);
    Ok(())
}

fn close(app: &mut App) -> Result<(), String> {
    app.browser.close_dialog();
    Ok(())
}

fn large_picture(app: &mut App) -> Result<Option<String>, String> {
    Ok(idle(app)?.filter(|_| app.pictures_ready()))
}

fn one(app: &mut App) -> Result<Option<String>, String> {
    let ready = large_picture(app)?;
    match app.browser.total() {
        Some(1) | None => Ok(ready),
        Some(n) if ready.is_some() => Err(format!("{n} studies")),
        _ => Ok(None),
    }
}

/// The library has another number of studies than before.
fn by(app: &mut App, change: i64) -> Result<Option<String>, String> {
    if app.importing().is_some() || app.browser.activities().next().is_some() {
        return Ok(None);
    }
    let before = i64::from(BEFORE.load(Ordering::Relaxed));
    let now = app.browser.total().map(i64::from);
    let there = now == Some(before + change) && !app.browser.asks();
    Ok(large_picture(app)?.filter(|_| there))
}

pub(super) fn one_more(app: &mut App) -> Result<Option<String>, String> {
    if let Some(e) = app.browser.trouble() {
        return Err(e.to_owned());
    }
    by(app, 1)
}

// Raw data

/// A ball in a noisy room, with a hole along its axis.
fn raw_file(path: &Path, format: &RawFormat) -> std::io::Result<()> {
    let mut bytes = vec![0; format.offset as usize];
    for z in 0..format.frames {
        for y in 0..format.height {
            for x in 0..format.width {
                let from = |at: u32, all: u32| f64::from(at) * 2.0 / f64::from(all) - 1.0;
                let (x_, y_) = (from(x, format.width), from(y, format.height));
                let far = x_ * x_ + y_ * y_;
                let ball = far + from(z, format.frames).powi(2) < 0.7 && far > 0.04;
                let noise = (x * 7 + y * 13 + z * 5) % 23;
                let value = if ball { 900 + (x + y) as i16 } else { -900 };
                bytes.extend((value + noise as i16).to_be_bytes());
            }
        }
    }
    std::fs::write(path, bytes)
}

fn open_raw(app: &mut App, dir: &Path) -> Result<(), String> {
    let path = dir.join("ball.raw");
    raw_file(&path, &RAW).map_err(|e| e.to_string())?;
    app.browser.open_raw(path);
    Ok(())
}

fn raw_sizes(app: &mut App) -> Result<(), String> {
    let dialog = app.browser.raw_dialog().ok_or("the question is not open")?;
    dialog.type_all(RAW);
    dialog.show(20);
    Ok(())
}

pub(super) fn raw_is_seen(app: &mut App) -> Result<Option<String>, String> {
    let dialog = app.browser.raw_dialog().ok_or("the question is not open")?;
    Ok(dialog.is_settled().then(String::new))
}

// A web address

/// A server on this computer that gives one DICOM file to whoever asks first.
fn serve(dir: &Path) -> Result<u16, String> {
    let failed = |e: std::io::Error| e.to_string();
    let folder = dir.join("web");
    std::fs::create_dir_all(&folder).map_err(failed)?;
    let raw = dir.join("one.raw");
    let one = RawFormat {
        frames: 1,
        width: 256,
        height: 256,
        ..RAW
    };
    raw_file(&raw, &one).map_err(failed)?;
    let about = RawAbout {
        patient_name: "Example^Web",
        patient_id: "WEB-1",
        study_description: "Fetched from a server",
        date: "20250131",
        time: "120000",
        place: None,
    };
    let mut n = 0;
    let mut uid = || {
        n += 1;
        Ok(format!("2.25.4711{n}"))
    };
    let mut file = std::fs::File::open(&raw).map_err(failed)?;
    let no = Default::default();
    raw_to_dicom(&one, &mut file, &about, &folder, &mut uid, &no, &|_| {})
        .map_err(|e| e.to_string())?;
    let bytes = std::fs::read(folder.join("0000000.dcm")).map_err(failed)?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(failed)?;
    let port = listener.local_addr().map_err(failed)?.port();
    std::thread::spawn(move || {
        let Ok((mut tcp, _)) = listener.accept() else {
            return;
        };
        let mut asked = [0; 4096];
        let _ = tcp.read(&mut asked);
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", bytes.len());
        let _ = tcp.write_all(head.as_bytes());
        let _ = tcp.write_all(&bytes);
    });
    Ok(port)
}

fn open_url(app: &mut App, dir: &Path) -> Result<(), String> {
    let port = serve(dir)?;
    app.browser.ask_url();
    let dialog = app.browser.url_dialog().ok_or("the question is not open")?;
    dialog.address = format!("http://127.0.0.1:{port}/image.dcm");
    Ok(())
}

// Merging

fn two_patients(app: &mut App) -> Result<(), String> {
    let row = |app: &App, i| app.browser.row(i).map(|r| (r.id, r.patient));
    let first = row(app, 0).ok_or("the library is empty")?;
    let total = app.browser.total().unwrap_or(0);
    let other = (1..total).find_map(|i| Some((i, row(app, i).filter(|r| r.1 != first.1)?)));
    let (place, other) = other.ok_or("only one patient")?;
    app.browser.select(0, first.0);
    app.browser.toggle(place, other.0);
    Ok(())
}

fn ask_merge(app: &mut App) -> Result<(), String> {
    app.browser.ask_merge();
    Ok(())
}

fn agree(app: &mut App) -> Result<(), String> {
    app.browser.agree();
    Ok(())
}

fn merged(app: &App) -> Result<(u32, viewer_library::StudyId), String> {
    let total = app.browser.total().unwrap_or(0);
    let row = (0..total).find_map(|i| {
        let row = app.browser.row(i)?;
        (row.merged_count > 0).then_some((i, row.id))
    });
    row.ok_or_else(|| "nothing is merged".into())
}

/// The number of patients says nothing: the patient may have other studies.
fn is_merged(app: &mut App) -> Result<Option<String>, String> {
    if let Some(e) = app.browser.trouble() {
        return Err(e.to_owned());
    }
    let ready = large_picture(app)?.filter(|_| !app.browser.asks() && merged(app).is_ok());
    match app.browser.selected().len() {
        1 | 0 => Ok(ready),
        n if ready.is_some() => Err(format!("{n} studies are still selected")),
        _ => Ok(None),
    }
}

fn is_apart(app: &mut App) -> Result<Option<String>, String> {
    if let Some(e) = app.browser.trouble() {
        return Err(e.to_owned());
    }
    Ok(large_picture(app)?.filter(|_| merged(app).is_err()))
}

fn show_merged(app: &mut App) -> Result<(), String> {
    let (place, study) = merged(app)?;
    app.browser.select(place, study);
    app.browser.show_merged();
    Ok(())
}

/// A node that is not there is enough for the question, and nothing is sent.
fn send_merged(app: &mut App) -> Result<(), String> {
    let (_, study) = merged(app)?;
    with(app, |desk, _| {
        desk.common.add_example_node();
        Ok(())
    })?;
    app.request(Request::To(Kind::Pacs, Command::SendStudies(vec![study])));
    Ok(())
}

fn send_asks(app: &mut App) -> Result<Option<String>, String> {
    let mixed = with(app, |desk, _| {
        let asks = desk.send.as_ref().filter(|s| s.found.is_some());
        Ok(asks.map(|s| s.mixed))
    })?;
    match mixed {
        Some(false) => Err("it does not say that there are two patients".into()),
        ready => Ok(ready.map(|_| String::new())),
    }
}

fn close_send(app: &mut App) -> Result<(), String> {
    with(app, |desk, _| {
        desk.send = None;
        Ok(())
    })
}

fn take_apart(app: &mut App) -> Result<(), String> {
    let (_, study) = merged(app)?;
    app.browser.close_dialog();
    app.browser.take_apart(study);
    Ok(())
}

// Compressing

fn first_study(app: &mut App) -> Result<(), String> {
    patients(app)?;
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    app.browser.select(0, study);
    Ok(())
}

fn pack(app: &mut App, how: Recode) -> Result<(), String> {
    app.browser.ask_pack(how);
    Ok(())
}

fn packed(app: &mut App) -> Result<Option<String>, String> {
    let runs = app.browser.activities().next().is_some();
    Ok(app.browser.packing_said().filter(|_| !runs))
}

// Albums

fn default_albums(app: &mut App) -> Result<(), String> {
    app.browser.create_default_albums();
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    app.browser.create_album("Teaching", vec![study]);
    app.browser.show_drawer(true);
    Ok(())
}

fn album_file(dir: &Path) -> PathBuf {
    dir.join("DatabaseAlbums.albums")
}

fn save_albums(app: &mut App, dir: &Path) -> Result<(), String> {
    app.browser.save_albums(album_file(dir));
    Ok(())
}

pub(super) fn saved(app: &mut App) -> Result<Option<String>, String> {
    if let Some(e) = app.browser.trouble() {
        return Err(e.to_owned());
    }
    Ok(app.browser.said().map(str::to_owned))
}

fn teaching(app: &App) -> Option<viewer_library::AlbumId> {
    app.browser.album_named("Teaching")
}

fn delete_album(app: &mut App) -> Result<(), String> {
    let album = teaching(app).ok_or("the album is not there")?;
    app.browser.delete_album(album);
    Ok(())
}

fn import_albums(app: &mut App, dir: &Path) -> Result<(), String> {
    match teaching(app) {
        Some(_) => return Err("the album is still there".into()),
        None => app.browser.import_albums(album_file(dir)),
    }
    Ok(())
}

fn asks(app: &mut App) -> Result<Option<String>, String> {
    Ok(app.browser.asks().then(String::new))
}

fn album_is_back(app: &mut App) -> Result<Option<String>, String> {
    let there = teaching(app).is_some() && !app.browser.asks();
    Ok(idle(app)?.filter(|_| there))
}

fn drawer(app: &mut App) -> Result<(), String> {
    // Nothing that was made on the way stays behind.
    let left = app.library().map(|l| incoming::left_over(l.root()).len());
    match left {
        Some(0) => {}
        _ => return Err("files that came in are left".into()),
    }
    app.browser.show_drawer(true);
    Ok(())
}
