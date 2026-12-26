//! Contours of an RT Structure Set, copies of them, and the newer tools for ROIs. Data: those of
//! the part "roi", with a structure set.

use super::base::OpenStudy;
use super::measure::{says, ui, widths};
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use crate::roi::{Names, Rois};
use eframe::egui;
use viewer_engine::Command;
use viewer_roi::Flip;
use viewer_roi_tools::Tool;

type Steps = Vec<Box<dyn Step>>;

fn act(
    name: &'static str,
    begin: fn(&mut Stage, &mut App, &egui::Context) -> Result<(), String>,
    check: fn(&mut Stage, &mut App) -> Result<(), String>,
) -> Box<dyn Step> {
    Box::new(Act { name, begin, check })
}

fn rois<'a>(stage: &Stage, app: &'a App) -> Result<&'a Rois, String> {
    Ok(stage.view(app).ok_or("no open study")?.rois())
}

/// By hand: polygons of 180, 90, 120 and 60 corners in ellipses. The body is without its hole.
const ON_THE_THIRD: [(&str, Option<&str>); 5] = [
    ("Body", Some("60.810 cm\u{b2}")),
    ("Tumour", Some("4.269 cm\u{b2}")),
    ("Heart", Some("4.522 cm\u{b2}")),
    ("Isocentre", None),
    ("Table", None),
];

pub fn steps() -> Steps {
    let mut steps: Steps = vec![
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "study".into(),
        }),
        act(
            "contours",
            |stage, app, _| {
                stage.view_mut(app)?.apply(Command::GoTo(2));
                Ok(())
            },
            |stage, app| {
                let there = rois(stage, app)?.structures_on(0);
                let there: Vec<_> = there.iter().map(|(n, a)| (&**n, a.as_deref())).collect();
                if there != ON_THE_THIRD {
                    return Err(format!("{there:?}"));
                }
                match rois(stage, app)?.notes_on_contours() {
                    [note] if note.contains("1 on no image that is here") => Ok(()),
                    notes => Err(format!("{notes:?}")),
                }
            },
        ),
        act(
            "the-panel",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.forget_notes();
                rois.show_structures(true, false);
                Ok(())
            },
            |_, _| Ok(()),
        ),
    ];
    widths(&mut steps);
    let more: Steps = vec![
        act(
            "copies-as-polygons",
            |stage, app, ctx| {
                let ui = ui(ctx);
                let settings = app.settings_mut().viewer.rois.clone();
                let rois = stage.view_mut(app)?.rois_mut();
                rois.set_tool(Some(Tool::Select));
                rois.copy_contours(&ui, &settings, false);
                Ok(())
            },
            |stage, app| {
                // The body with its hole is one.
                let polygon = "Closed polygon";
                let all = [polygon, polygon, polygon, polygon, "Point", "Open polygon"];
                kinds(stage, app, &all)?;
                says(stage, app, "Area 60.810 cm\u{b2}")
            },
        ),
        act(
            "copies-as-brushes",
            |stage, app, ctx| {
                let ui = ui(ctx);
                let settings = app.settings_mut().viewer.rois.clone();
                let rois = stage.view_mut(app)?.rois_mut();
                rois.undo(true);
                rois.show_structures(true, true);
                rois.copy_contours(&ui, &settings, true);
                Ok(())
            },
            |stage, app| {
                let all = ["Brush", "Brush", "Brush", "Point", "Open polygon"];
                kinds(stage, app, &all)
            },
        ),
        act(
            "originals-are-hidden",
            |stage, app, _| {
                stage.view_mut(app)?.rois_mut().show_structures(true, true);
                Ok(())
            },
            |_, _| Ok(()),
        ),
        act(
            "on-the-next-image-as-well",
            |stage, app, _| {
                stage
                    .view_mut(app)?
                    .rois_mut()
                    .show_structures(false, false);
                stage.view_mut(app)?.apply(Command::GoTo(3));
                Ok(())
            },
            |stage, app| kinds(stage, app, &["Brush", "Brush", "Brush", "Open polygon"]),
        ),
        act(
            "brushes-to-polygons",
            |stage, app, ctx| {
                let ui = ui(ctx);
                let rois = stage.view_mut(app)?.rois_mut();
                rois.select_on(0, 0);
                rois.make_polygons(&ui);
                Ok(())
            },
            |stage, app| {
                let all = ["Closed polygon", "Brush", "Brush", "Open polygon"];
                kinds(stage, app, &all)
            },
        ),
        act(
            "flipped-top-to-bottom",
            |stage, app, ctx| {
                let ui = ui(ctx);
                stage.view_mut(app)?.rois_mut().flip(&ui, Flip::Vertical);
                Ok(())
            },
            |stage, app| {
                // The hole was above the middle.
                let on_image = rois(stage, app)?.on_image(0);
                let hole = |y| !on_image[0].contains(viewer_roi::Point::new(100.0, y));
                match (hole(48.0), hole(112.0)) {
                    (false, true) => Ok(()),
                    found => Err(format!("the hole is at {found:?}")),
                }
            },
        ),
        act(
            "axis",
            |stage, app, _| {
                let settings = &mut app.settings_mut().viewer.rois;
                settings.contours = false;
                settings.names = Names::Numbered;
                let view = stage.view_mut(app)?;
                view.apply(Command::GoTo(0));
                view.rois_mut().set_tool(Some(Tool::Select));
                Ok(())
            },
            |_, _| Ok(()),
        ),
        act(
            "bone-axis",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.undo(true);
                rois.undo(true);
                rois.undo(true);
                let bone = [[30.0, 40.0], [60.0, 40.0], [60.0, 100.0], [30.0, 100.0]];
                rois.draw(0, Tool::Axis, &bone, true)
            },
            // 60 rows of 0.8 mm, and 30 columns of 0.5 mm.
            |stage, app| {
                kinds(stage, app, &["Bone axis"])?;
                says(stage, app, "Bone Axis 1")?;
                says(stage, app, "Axis 1 4.800 cm")?;
                says(stage, app, "Axis 2 1.500 cm")
            },
        ),
        act(
            "perpendicular-distance",
            |stage, app, _| {
                let rois = stage.view_mut(app)?.rois_mut();
                rois.draw(
                    0,
                    Tool::Perpendicular,
                    &[[110.0, 50.0], [170.0, 50.0]],
                    false,
                )
            },
            // At 0.2 and 0.4 of 30 mm, and 0.4 of it long.
            |stage, app| {
                kinds(stage, app, &["Bone axis", "Perpendicular distance"])?;
                says(stage, app, "Perpendicular Distance 1")?;
                says(stage, app, "A 3.000 cm")?;
                says(stage, app, "B-C 6.000 mm")
            },
        ),
    ];
    steps.extend(more);
    widths(&mut steps);
    let more: Steps = vec![
        act(
            "only-of-the-selected",
            |stage, app, _| {
                let settings = &mut app.settings_mut().viewer.rois;
                settings.only_selected = true;
                settings.letters = 20.0;
                stage.view_mut(app)?.rois_mut().select_on(0, 1);
                Ok(())
            },
            |stage, app| match rois(stage, app)?.labels() {
                [one] if one.lines[0] == "Perpendicular Distance 1" => Ok(()),
                labels => Err(format!("{} texts", labels.len())),
            },
        ),
        act(
            "as-before",
            |stage, app, _| {
                let usual = crate::roi::Settings::default();
                app.settings_mut().viewer.rois = usual;
                stage.view_mut(app)?.rois_mut().set_tool(None);
                Ok(())
            },
            |_, _| Ok(()),
        ),
    ];
    steps.extend(more);
    steps
}

fn kinds(stage: &Stage, app: &App, wanted: &[&str]) -> Result<(), String> {
    super::regions::kinds(stage, app, wanted)
}
