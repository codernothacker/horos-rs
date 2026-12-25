//! The magnifying glass, own colour and opacity tables, own windows, and the places of the
//! texts. On the studies of the part "tools".

use super::base::{CloseStudy, OpenStudy, Pixels, only_images};
use super::tools::{content, series, widths};
use super::viewer::{Act, expect};
use super::{Picture, PixelCheck, Stage, Step};
use crate::app::App;
use crate::timing::Action;
use crate::viewer::{Settings, StudyView};
use eframe::egui::{self, ViewportId, vec2};
use viewer_engine::{
    AnnotationField, Command, OwnColorTable, OwnOpacityTable, OwnWindow, PixelUnit, Zoom,
};
use viewer_types::Window;

/// As a file of the CLUT editor of Horos: from blue to yellow.
const TABLE: [&str; 3] = ["Red", "Green", "Blue"];

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps = fused();
    steps.extend(gray());
    steps
}

/// The settings and the view together.
fn change(
    stage: &mut Stage,
    app: &mut App,
    act: impl FnOnce(&mut StudyView, &mut Settings) -> Result<(), String>,
) -> Result<(), String> {
    let mut settings = app.settings_mut().viewer.clone();
    let done = act(stage.view_mut(app)?, &mut settings);
    app.settings_mut().viewer = settings;
    done
}

fn texts(app: &mut App, on: bool) {
    app.settings_mut().viewer.annotations = on;
}

fn fused() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(OpenStudy {
            place: 1,
            layout: Some((1, 2)),
            name: "pet-and-ct".into(),
        }),
        Box::new(Act {
            name: "ct-and-pet",
            begin: |stage, app, _| {
                let id = stage.view.ok_or("no open study")?;
                let (ct, pet) = (series(stage, app, "CT")?, series(stage, app, "PET")?);
                app.with_view(id, |v, s| {
                    v.show_series(0, ct, s);
                    v.show_series(1, pet, s);
                });
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "fusion",
            begin: |stage, app, _| {
                let id = stage.view.ok_or("no open study")?;
                let pet = series(stage, app, "PET")?;
                app.with_view(id, |v, s| v.fuse(0, pet, s));
                stage.view_mut(app)?.apply_to_all(&Command::GoTo(29));
                Ok(())
            },
            check: |stage, app| {
                let on_top = content(stage, app, 0)?.over();
                let look = on_top.is_some_and(|o| o.look.is_some());
                expect("a series on top", &[look], &[true])
            },
        }),
        Box::new(Glass("fusion", 0, [0.66, 0.36])),
        Box::new(Glass("edge", 1, [0.85, 0.5])),
        Box::new(Act {
            name: "opacity-table",
            begin: |stage, app, _| {
                change(stage, app, |view, settings| {
                    settings.annotations = true;
                    view.magnify(false);
                    view.activate(0);
                    let table = OwnOpacityTable {
                        name: "Hot spots only".into(),
                        points: vec![[60.0, 0.0], [90.0, 0.8], [255.0, 1.0]],
                    };
                    view.keep_opacity(&table, settings)?;
                    view.edit_opacity();
                    Ok(())
                })
            },
            check: |stage, app| {
                let over = content(stage, app, 0)?.over().ok_or("no fusion")?;
                let look = over.look.as_ref().ok_or("no look")?;
                expect("table", &[look.opacity_name()], &[Some("Hot spots only")])
            },
        }),
        Box::new(Pixels),
        Box::new(CloseStudy { then_all: false }),
    ]
}

fn gray() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            place: 2,
            layout: Some((1, 2)),
            name: "own-tables".into(),
        }),
        Box::new(Act {
            name: "two-series",
            begin: |stage, app, _| {
                texts(app, true);
                let id = stage.view.ok_or("no open study")?;
                let names = ["Mixed order", "Across"].map(|n| series(stage, app, n));
                for (tile, series) in names.into_iter().enumerate() {
                    let series = series?;
                    app.with_view(id, |v, s| v.show_series(tile, series, s));
                }
                stage.view_mut(app)?.activate(0);
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "colour-table",
            begin: |stage, app, _| {
                change(stage, app, |view, settings| {
                    let mut table = OwnColorTable::new();
                    table.name = "Night".into();
                    table.stops[0].color = [0, 0, 90];
                    table.stops.insert(
                        1,
                        viewer_engine::ColorStop {
                            at: 140,
                            color: [230, 120, 0],
                        },
                    );
                    view.keep_colors(&table, settings)?;
                    view.edit_colors();
                    Ok(())
                })
            },
            check: |stage, app| {
                let clut = &content(stage, app, 0)?.viewport.state().clut;
                let own = viewer_engine::Clut::Named("Night".into());
                expect("colours", &[clut], &[&own])
            },
        }),
    ];
    steps.extend(widths(false));
    steps.extend([
        Box::new(Pixels) as Box<dyn Step>,
        Box::new(Glass("colours", 0, [0.4, 0.62])),
        Box::new(Act {
            name: "file-of-horos",
            begin: |stage, app, _| {
                let path = stage.dir.join("Blue to yellow.plist");
                std::fs::write(&path, plist()).map_err(|e| e.kind().to_string())?;
                texts(app, true);
                change(stage, app, |view, settings| {
                    view.magnify(false);
                    view.read_tables(&path, settings);
                    Ok(())
                })
            },
            check: |_, _| {
                let own = viewer_engine::own();
                let table = own.colors.iter().find(|t| t.name == "Blue to yellow");
                let colors = table.ok_or("the table is missing")?.colors();
                expect(
                    "colours",
                    &[colors[0], colors[200]],
                    &[[0, 0, 255], [200, 200, 55]],
                )
            },
        }),
        Box::new(Act {
            name: "own-window",
            begin: |stage, app, _| {
                change(stage, app, |view, settings| {
                    let window = Window {
                        center: 90.0,
                        width: 180.0,
                    };
                    let unit = PixelUnit::Hounsfield;
                    let made = OwnWindow::new("Soft parts", "CT", &unit, None, window);
                    view.keep_window(made, window, settings)?;
                    view.add_window();
                    Ok(())
                })
            },
            check: |stage, app| {
                let now = content(stage, app, 0)?.viewport.windowing();
                let now = now.ok_or("no window")?.window;
                expect("window", &[now.center, now.width], &[90.0, 180.0])
            },
        }),
        Box::new(Act {
            name: "places-of-texts",
            begin: |stage, app, _| {
                change(stage, app, |view, settings| {
                    settings.set_level(crate::viewer::Level::Full);
                    let mut layout = settings.own.texts.layout(Some("CT"));
                    layout.put(AnnotationField::Window, Some(3));
                    layout.put(AnnotationField::StudyDescription, None);
                    // It stays all the same.
                    layout.put(AnnotationField::PatientName, None);
                    StudyView::keep_texts(Some("CT"), layout, settings);
                    view.edit_texts();
                    Ok(())
                })
            },
            check: |stage, app| {
                let content = content(stage, app, 0)?;
                let all = content.cells().iter().flat_map(|c| &c.written);
                let all: Vec<_> = all.map(|(t, _)| t.replace('\u{a0}', " ")).collect();
                let window = all.iter().any(|t| t.contains("WL"));
                expect("window", &[window], &[true])
            },
        }),
    ]);
    steps.extend(widths(false));
    steps.push(Box::new(Act {
        name: "editors-closed",
        begin: |stage, app, _| {
            change(stage, app, |view, settings| {
                view.close_editors();
                settings.own = viewer_engine::Own::default();
                settings.own.install();
                Ok(())
            })
        },
        check: |_, _| Ok(()),
    }));
    steps.push(Box::new(CloseStudy { then_all: false }));
    steps
}

/// 256 real numbers for each of the three colours, as Horos writes them.
fn plist() -> String {
    let mut text = String::from("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>");
    for (channel, name) in TABLE.into_iter().enumerate() {
        text += &format!("<key>{name}</key><array>");
        for i in 0..256 {
            let value = if channel == 2 { 255 - i } else { i };
            text += &format!("<integer>{value}</integer>");
        }
        text += "</array>";
    }
    text + "</dict></plist>"
}

/// The glass over a part of a tile, compared with the CPU.
struct Glass(&'static str, usize, [f32; 2]);

impl Step for Glass {
    fn name(&self) -> String {
        format!("magnifying-glass-{}", self.0)
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        only_images(app, true);
        let view = stage.view_mut(app)?;
        view.apply_to_all(&Command::SetZoom(Zoom::Fit));
        view.close_editors();
        view.magnify(true);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let shown = stage.view(app).ok_or("no open study")?.expected()?;
        let Some(tile) = shown.iter().find(|e| e.tile == self.1 + 1) else {
            return Ok(false);
        };
        let [left, top, width, height] = tile.place.map(|v| v as f32);
        let at = vec2(left + width * self.2[0], top + height * self.2[1]);
        let at = (at / ctx.pixels_per_point()).to_pos2();
        if ctx.pointer_latest_pos() != Some(at) {
            super::send_events(ctx, vec![egui::Event::PointerMoved(at)]);
            return Ok(false);
        }
        Ok(content(stage, app, self.1)?.lens().is_some() && stage.settled(app))
    }

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        pictures: &[Picture],
    ) -> Result<(), String> {
        only_images(app, false);
        let root = pictures.iter().find(|p| p.0 == ViewportId::ROOT);
        let picture = &root.ok_or("no picture of the main window")?.1;
        let view = stage.view(app).ok_or("no open study")?;
        let lens = view.expected_lens()?.ok_or("no magnifying glass")?;
        let factor = content(stage, app, self.1)?.lens().map(|l| l.factor);
        let factor = factor.ok_or("no magnifying glass")?;
        let scale = picture.width() as f64 / f64::from(app.width_in_points().max(1.0));
        let [left, top, width, height] = lens.place.map(|v| v as usize);
        // The edge, and how much larger it is.
        let (border, foot) = ((5.0 * scale).ceil() as usize, (24.0 * scale) as usize);
        let (mut worst, mut compared) = (0, 0);
        for y in border..height.saturating_sub(foot) {
            for x in border..width.saturating_sub(border) {
                let shown = picture.pixels()[(top + y) * picture.width() + left + x];
                for (s, w) in shown.to_array().iter().zip(lens.pixels[y * width + x]) {
                    worst = worst.max(s.abs_diff((w * 255.0).round() as u8));
                }
                compared += 1;
            }
        }
        stage.note = Some(format!(
            "{width} x {height} pixels, {factor:.1} times larger"
        ));
        stage.pixels.push(PixelCheck {
            tile: lens.tile,
            image: lens.image,
            size: lens.size,
            compared,
            largest_difference: worst,
        });
        expect("tile", &[lens.tile], &[self.1 + 1])?;
        if compared == 0 {
            return Err("nothing was compared".into());
        }
        if worst > 2 {
            return Err(format!("the glass differs by {worst} of 255"));
        }
        Ok(())
    }
}
