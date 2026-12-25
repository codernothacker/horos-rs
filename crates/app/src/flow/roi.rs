//! ROIs: every kind is drawn, saved, and there again after the study was closed and after the
//! program was started again. Data: `make_test_data roi`.

use super::base::OpenStudy;
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::viewer::marked::Marked;
use crate::viewer::{StudyView, ViewRequest};
use eframe::egui::{self, Color32, ColorImage, ViewportId};
use serde::{Deserialize, Serialize};
use viewer_roi::{Point, Roi, Shape};
use viewer_roi_tools::Tool;

pub fn steps(restarts: usize) -> Vec<Box<dyn Step>> {
    if restarts > 0 {
        return vec![Box::new(Again {
            name: "after-a-lost-device",
            from: "with-one-more",
        })];
    }
    let mut steps: Vec<Box<dyn Step>> = vec![Box::new(OpenStudy {
        place: 0,
        layout: Some((1, 1)),
        name: "study".into(),
    })];
    steps.push(Box::new(Draw {
        name: "every-kind-with-its-tool",
        put_away: false,
    }));
    steps.push(Box::new(Draw {
        name: "every-kind",
        put_away: true,
    }));
    steps.push(Box::new(Close));
    steps.push(Box::new(OpenStudy {
        place: 0,
        layout: Some((1, 1)),
        name: "opened-again".into(),
    }));
    steps.push(Box::new(Again {
        name: "the-same-as-before",
        from: "every-kind",
    }));
    for on in [true, false] {
        steps.push(Box::new(Beside { on }));
    }
    for on in [true, false] {
        steps.push(Box::new(MarkedImages { on }));
    }
    steps.push(Box::new(Many { selected: false }));
    steps.push(Box::new(Many { selected: true }));
    steps.push(Box::new(OneMore));
    steps.push(Box::new(Lose));
    steps
}

/// Tool, points in pixels of the image, and whether they are clicks instead of a drag.
type Drawing = (Tool, &'static [[f64; 2]], bool);

const DRAWINGS: [Drawing; 13] = [
    (Tool::Length, &[[10.0, 12.0], [50.0, 32.0]], false),
    (Tool::Arrow, &[[70.0, 12.0], [100.0, 30.0]], false),
    (
        Tool::Angle,
        &[[120.0, 10.0], [120.0, 35.0], [155.0, 35.0]],
        true,
    ),
    (
        Tool::Cobb,
        &[[165.0, 8.0], [195.0, 12.0], [165.0, 36.0], [195.0, 30.0]],
        true,
    ),
    (Tool::Rect, &[[9.5, 55.5], [39.5, 70.5]], false),
    (Tool::Oval, &[[75.0, 65.0], [92.0, 75.0]], false),
    (
        Tool::ClosedPolygon,
        &[[110.0, 55.0], [140.0, 58.0], [135.0, 80.0], [112.0, 76.0]],
        true,
    ),
    (
        Tool::OpenPolygon,
        &[[155.0, 58.0], [170.0, 75.0], [180.0, 58.0], [192.0, 75.0]],
        true,
    ),
    (
        Tool::Pencil,
        &[
            [15.0, 105.0],
            [30.0, 100.0],
            [42.0, 112.0],
            [30.0, 125.0],
            [14.0, 118.0],
        ],
        false,
    ),
    (Tool::Point, &[[75.0, 110.0]], false),
    (Tool::Text, &[[100.0, 105.0]], false),
    (Tool::Brush, &[[150.0, 105.0], [175.0, 115.0]], false),
    (Tool::Eraser, &[[162.0, 110.0], [163.0, 110.5]], false),
];

/// What is on the image, to compare it with what comes back.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Shown {
    rois: Vec<String>,
    values: Vec<Vec<String>>,
}

impl Shown {
    fn now(stage: &Stage, app: &App) -> Result<Self, String> {
        let rois = stage.view(app).ok_or("no open study")?.rois();
        let on_image = rois.on_image(0);
        Ok(Self {
            // Every digit of every number.
            rois: on_image.iter().map(|r| format!("{r:?}")).collect(),
            values: rois.labels().iter().map(|l| l.lines.clone()).collect(),
        })
    }
}

/// The part of the main window with the image. Without the text on it: that has the value
/// under the pointer, which may lie anywhere.
fn image_part(stage: &Stage, app: &App, pictures: &[Picture]) -> Result<ColorImage, String> {
    let main = pictures.iter().find(|p| p.0 == ViewportId::ROOT);
    let picture = &main.ok_or("no picture")?.1;
    let rois = stage.view(app).ok_or("no open study")?.rois();
    let rect = rois.image_rect(0).ok_or("no image")?;
    let scale = picture.width() as f32 / app.width_in_points();
    let px = |v: f32| (v * scale).round().max(0.0) as usize;
    let (left, top) = (px(rect.left()), px(rect.top()));
    let right = px(rect.right()).min(picture.width());
    let bottom = px(rect.bottom()).min(picture.height());
    let rows = (top..bottom).flat_map(|y| {
        let row = &picture.pixels()[y * picture.width()..][left..right];
        row.iter().copied()
    });
    let size = [right.saturating_sub(left), bottom.saturating_sub(top)];
    Ok(ColorImage::new(size, rows.collect()))
}

fn note(stage: &mut Stage, app: &App, pictures: &[Picture], name: &str) -> Result<(), String> {
    let shown = Shown::now(stage, app)?;
    let failed = |e: std::io::Error| e.to_string();
    let text = serde_json::to_vec_pretty(&shown).map_err(|e| e.to_string())?;
    std::fs::write(stage.dir.join(format!("{name}.json")), text).map_err(failed)?;
    let part = image_part(stage, app, pictures)?;
    let mut bytes = (part.width() as u64).to_le_bytes().to_vec();
    bytes.extend(part.pixels().iter().flat_map(|p| p.to_array()));
    std::fs::write(stage.dir.join(format!("{name}.raw")), bytes).map_err(failed)
}

fn compare(stage: &mut Stage, app: &App, pictures: &[Picture], name: &str) -> Result<(), String> {
    let read = |end: &str| {
        let file = stage.dir.join(format!("{name}.{end}"));
        std::fs::read(file).map_err(|e| e.to_string())
    };
    let before: Shown = serde_json::from_slice(&read("json")?).map_err(|e| e.to_string())?;
    let now = Shown::now(stage, app)?;
    if before != now {
        return Err(format!("{now:?} is shown instead of {before:?}"));
    }
    let raw = read("raw")?;
    let (width, raw) = raw.split_first_chunk::<8>().ok_or("no picture")?;
    let part = image_part(stage, app, pictures)?;
    let size = [
        u64::from_le_bytes(*width) as usize,
        raw.len() / 4 / (u64::from_le_bytes(*width) as usize).max(1),
    ];
    if size != part.resolution() {
        return Err(format!(
            "the image has {:?} pixels instead of {size:?}",
            part.resolution()
        ));
    }
    let old = raw.as_chunks::<4>().0.iter();
    let old = old.map(|c| Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3]));
    let other = old.zip(part.pixels()).filter(|(a, b)| a != *b).count();
    let rois = now.rois.len();
    stage.note = Some(format!("{rois} ROIs, {other} pixels of the picture differ"));
    if other > 0 {
        return Err(format!("{other} pixels of the picture differ"));
    }
    Ok(())
}

struct Draw {
    name: &'static str,
    /// Ends the tool, so that nothing is selected.
    put_away: bool,
}

impl Step for Draw {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        super::base::only_images(app, true);
        let rois = stage.view_mut(app)?.rois_mut();
        if self.put_away {
            rois.set_tool(None);
        } else {
            // The images are described from now on.
            rois.set_tool(Some(Tool::Select));
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let rois = stage.view_mut(app)?.rois_mut();
        if !self.put_away && rois.is_described(0) && rois.on_image(0).is_empty() {
            for (tool, points, clicks) in DRAWINGS {
                rois.draw(0, tool, points, clicks)?;
            }
            // Drawn in the next frame.
            return Ok(false);
        }
        let all = rois.on_image(0).len() == DRAWINGS.len() - 1;
        // Until it is saved, the bar would still change.
        Ok(all && stage.settled(app) && !stage.view_mut(app)?.rois().is_unsaved())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, all: &[Picture]) -> Result<(), String> {
        let noted = note(stage, app, all, self.name);
        super::base::only_images(app, false);
        noted
    }
}

struct Close;

impl Step for Close {
    fn name(&self) -> String {
        "closed".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let id = stage.view.ok_or("no open study")?;
        app.view_request(id, ViewRequest::Close);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let closed = stage.view(app).is_none();
        if closed {
            stage.view = None;
        }
        Ok(closed)
    }
}

struct Again {
    name: &'static str,
    from: &'static str,
}

impl Step for Again {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        super::base::only_images(app, true);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if stage.view.is_none() {
            stage.view = app.open_views().first().copied();
        }
        // With the message the images are smaller. The user has read and closed it.
        app.close_messages();
        let settled = stage.view(app).is_some_and(StudyView::settled);
        Ok(settled && app.views_settled() && app.pictures_ready())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, all: &[Picture]) -> Result<(), String> {
        let same = compare(stage, app, all, self.from);
        super::base::only_images(app, false);
        same
    }
}

/// The list, the statistics of one ROI, and a region that grows through the series.
struct Beside {
    on: bool,
}

impl Step for Beside {
    fn name(&self) -> String {
        let name = if self.on {
            "list-and-region"
        } else {
            "list-put-away"
        };
        name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.settings_mut().viewer.rois.list = self.on;
        let rois = stage.view_mut(app)?.rois_mut();
        if self.on {
            rois.try_growing(0, [60.0, 90.0], 10.0)
        } else {
            rois.end_growing();
            rois.set_tool(None);
            Ok(())
        }
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let settled = stage.settled(app);
        let rois = stage.view_mut(app)?.rois();
        Ok(settled && (!self.on || (rois.has_region() && rois.has_details())))
    }
}

/// "ROIs & Keys" of the list, and back to the series.
struct MarkedImages {
    on: bool,
}

impl Step for MarkedImages {
    fn name(&self) -> String {
        let name = if self.on {
            "rois-and-keys"
        } else {
            "back-to-the-series"
        };
        name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = stage.view_mut(app)?.study;
        if self.on {
            app.open_marked(Marked::Both, vec![study], None);
        } else {
            let library = app.library().ok_or("no library")?.clone();
            let series = library.series(study).map_err(|e| e.to_string())?;
            app.open(
                study,
                series.iter().find(|s| s.frame_count > 0).map(|s| s.id),
            );
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let shown = stage.view_mut(app)?.tile_series(0);
        let marked = shown.is_some_and(|s| Marked::of(s).is_some());
        Ok(marked == self.on && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let view = stage.view_mut(app)?;
        let count = view.active().map(|c| c.viewport.frame_count());
        let rois = view.rois().on_image(0).len();
        stage.note = Some(format!("{count:?} images, {rois} ROIs on the first"));
        if rois == 0 || (self.on && count != Some(1)) {
            return Err("not the image with the ROIs".into());
        }
        Ok(())
    }
}

/// Far more ROIs on one image than anybody draws, as a program may write them, and then all of
/// them selected. They are taken away again.
struct Many {
    selected: bool,
}

const MANY: u32 = 5000;

impl Step for Many {
    fn name(&self) -> String {
        let selected = if self.selected { "-selected" } else { "" };
        format!("thousands-of-rois{selected}")
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let rois = stage.view_mut(app)?.rois_mut();
        if self.selected {
            return rois.select_all_on(0);
        }
        let one = |i: u32| {
            let at = Point::new(
                f64::from(i % 100) * 1.9 + 4.0,
                f64::from(i / 100) * 2.5 + 8.0,
            );
            Roi::new(Shape::Oval {
                center: at,
                rx: 0.8,
                ry: 1.0,
            })
        };
        rois.put(0, (0..MANY).map(one))
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    /// The software adapter needs its time for so many lines.
    fn slow_by_nature(&self) -> bool {
        true
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let rois = stage.view_mut(app)?.rois_mut();
        let (all, labels) = (rois.on_image(0).len(), rois.labels().len());
        stage.note = Some(format!("{all} ROIs, values of {labels}"));
        if self.selected {
            // Those that were drawn come back alone.
            rois.set_tool(None);
            rois.undo(true);
        }
        let right = if self.selected {
            (100..=201).contains(&labels)
        } else {
            labels <= 1
        };
        (all > MANY as usize && right)
            .then_some(())
            .ok_or_else(|| "too many values, or too few".into())
    }
}

struct OneMore;

impl Step for OneMore {
    fn name(&self) -> String {
        "with-one-more".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        super::base::only_images(app, true);
        let rois = stage.view_mut(app)?.rois_mut();
        rois.draw(0, Tool::Length, &[[60.0, 140.0], [120.0, 150.0]], false)?;
        rois.set_tool(None);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, all: &[Picture]) -> Result<(), String> {
        let noted = note(stage, app, all, "with-one-more");
        super::base::only_images(app, false);
        noted
    }
}

/// Right after it, the device is gone. Never done: the program ends.
struct Lose;

impl Step for Lose {
    fn name(&self) -> String {
        "lose-the-device".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let saved = !stage.view_mut(app)?.rois().is_unsaved();
        stage.note = Some(format!("saved before: {saved}"));
        app.gpu().ok_or("no device")?.device.destroy();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(false)
    }
}
