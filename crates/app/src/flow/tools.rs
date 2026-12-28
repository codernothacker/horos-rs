//! Filters, subtraction, colours, the order of images, and the panels for them.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::viewer::{Act, expect};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command as Order, FeatureTab, Kind, Request};
use crate::movie::Format;
use crate::viewer::order::By;
use crate::viewer::{Content, State, StudyView};
use eframe::egui::{self, ViewportCommand, ViewportId, vec2};
use viewer_engine::{Channel, Command, Kernel, Zoom};
use viewer_library::SeriesId;
use viewer_types::Pixels as Values;

/// How the patient has moved, and how dark the vessels are, as in `make_test_data`.
const MOVED: [f64; 2] = [2.4, -1.3];
const CONTRAST: f64 = 500.0;
/// An image with contrast, from 0.
const LATE: usize = 8;

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps = angiogram();
    steps.extend(order());
    steps.extend(pet());
    steps.extend(legs());
    steps
}

/// Nothing may cover anything at these widths.
pub fn widths(panels: bool) -> Vec<Box<dyn Step>> {
    let mut all = vec![(Some(1000.0), false)];
    all.extend([1600.0, 2752.0].map(|w| (Some(w), panels)));
    if panels {
        // There is room for one panel only, so it takes the place of the other.
        all.push((Some(1000.0), true));
    }
    all.push((None, false));
    let step = |(width, position)| Box::new(Width(width, position, 0)) as Box<dyn Step>;
    all.into_iter().map(step).collect()
}

fn angiogram() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            // They are sorted by name.
            place: 0,
            layout: Some((1, 2)),
            name: "angiogram".into(),
        }),
        Box::new(Act {
            name: "run-twice",
            begin: |stage, app, _| {
                let series = series(stage, app, "Contrast run")?;
                let id = stage.view.ok_or("no open study")?;
                app.with_view(id, |v, s| {
                    (0..2).for_each(|tile| v.show_series(tile, series, s))
                });
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "subtraction",
            begin: |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.apply_to_all(&Command::GoTo(LATE));
                view.activate(1);
                let id = stage.view.ok_or("no open study")?;
                app.with_view(id, |v, s| v.subtract_with(Some(1), s.loader));
                Ok(())
            },
            check: |stage, app| {
                let rest = left_over(stage, app)?;
                stage.note = Some(format!("the bones leave {rest:.1}"));
                if rest > 25.0 {
                    Ok(())
                } else {
                    Err(format!("only {rest}"))
                }
            },
        }),
        Box::new(Act {
            name: "the-shift-is-found",
            begin: |stage, app, ctx| {
                stage.view_mut(app)?.find_shift(ctx);
                Ok(())
            },
            check: |stage, app| {
                let (mask, how) = content(stage, app, 1)?.subtraction().ok_or("no mask")?;
                expect("mask", &[mask], &[2])?;
                let far = how.shift.iter().zip(MOVED).map(|(a, b)| (a - b).abs());
                if far.fold(0.0, f64::max) > 0.1 {
                    return Err(format!("{:?} instead of {MOVED:?}", how.shift));
                }
                let rest = left_over(stage, app)?;
                let [right, down] = how.shift;
                stage.note = Some(format!(
                    "mask moved {right:.2} right and {down:.2} down, the bones leave {rest:.1}"
                ));
                if rest < 9.0 {
                    Ok(())
                } else {
                    Err(format!("{rest} is left"))
                }
            },
        }),
        Box::new(Pixels),
    ];
    steps.extend(widths(false));
    steps.push(Box::new(CloseStudy { then_all: false }));
    steps
}

fn order() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            place: 2,
            layout: Some((2, 2)),
            name: "order-and-colours".into(),
        }),
        Box::new(Act {
            name: "four-series",
            begin: |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                let id = stage.view.ok_or("no open study")?;
                let names = ["Mixed order", "Across", "Colours", "With a table"];
                for (tile, name) in names.into_iter().enumerate() {
                    let series = series(stage, app, name)?;
                    app.with_view(id, |v, s| v.show_series(tile, series, s));
                }
                stage.view_mut(app)?.activate(0);
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "sorted-by-place",
            begin: |stage, app, _| {
                stage.view_mut(app)?.content_in(0)?.sort(By::LocationUp);
                Ok(())
            },
            check: |stage, app| {
                let content = content(stage, app, 0)?;
                let slices = &content.geometry().slices;
                let z = slices
                    .iter()
                    .filter_map(|s| Some(s.as_ref()?.plane.origin[2]));
                let z: Vec<f64> = z.collect();
                expect(
                    "places",
                    &z,
                    &std::array::from_fn::<_, 12, _>(|i| i as f64 * 4.0),
                )
            },
        }),
        Box::new(Act {
            name: "flipped",
            begin: |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.apply(Command::GoTo(6));
                let id = stage.view.ok_or("no open study")?;
                app.with_view(id, |v, s| {
                    if let Ok(content) = v.content_in(0) {
                        content.flip_series(s.loader);
                    }
                });
                Ok(())
            },
            check: |stage, app| {
                let content = content(stage, app, 0)?;
                let plane = content
                    .header()
                    .and_then(|h| h.geometry)
                    .ok_or("no place")?;
                let places = [content.viewport.state().frame as f64, plane.origin[2]];
                expect("image and place", &places, &[5.0, 24.0])
            },
        }),
        Box::new(Act {
            name: "filter-colours-and-table",
            begin: |stage, app, _| {
                app.settings_mut().viewer.use_voi_lut = false;
                let view = stage.view_mut(app)?;
                let known = Kernel::known();
                let edge = known.into_iter().find(|k| k.name.contains("Laplacian"));
                let edge = edge.unwrap_or_else(Kernel::sharpen);
                view.content_in(0)?.set_filter(Some(edge), false);
                view.content_in(2)?.set_gray(Some(Channel::Red));
                Ok(())
            },
            check: |stage, app| {
                let Values::Gray(v) = &pixels(stage, app, 2)? else {
                    return Err("still colours".into());
                };
                expect("red of the square", &[v[50 * 120 + 40]], &[200.0])?;
                let table = content(stage, app, 3)?.shown().ok_or("no image")?.1;
                expect("table", &[table.frame.voi_lut.is_some()], &[false])
            },
        }),
        Box::new(Pixels),
        Box::new(Act {
            name: "panels",
            begin: |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                app.settings_mut().viewer.use_voi_lut = true;
                let id = stage.view.ok_or("no open study")?;
                app.with_view(id, |v, s| v.set_layout(1, 2, s));
                let view = stage.view_mut(app)?;
                view.activate(0);
                view.apply_to_all(&Command::SetZoom(Zoom::Fit));
                view.show_panels(true);
                Ok(())
            },
            check: |stage, app| match content(stage, app, 0)?.state() {
                State::Shown => Ok(()),
                state => Err(format!("{state:?}")),
            },
        }),
    ];
    steps.extend(widths(true));
    steps.push(Box::new(Act {
        name: "panels-closed",
        begin: |stage, app, _| {
            stage.view_mut(app)?.show_panels(false);
            Ok(())
        },
        check: |_, _| Ok(()),
    }));
    steps.push(Box::new(CloseStudy { then_all: false }));
    steps
}

fn pet() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(OpenStudy {
            place: 1,
            layout: Some((1, 2)),
            name: "pet-and-ct".into(),
        }),
        Box::new(Act {
            name: "ct-twice",
            begin: |stage, app, _| {
                let id = stage.view.ok_or("no open study")?;
                let ct = series(stage, app, "CT")?;
                app.with_view(id, |v, s| {
                    (0..2).for_each(|tile| v.show_series(tile, ct, s))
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
                app.with_view(id, |v, s| (0..2).for_each(|tile| v.fuse(tile, pet, s)));
                stage.view_mut(app)?.apply_to_all(&Command::GoTo(29));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "flattened",
            begin: |stage, app, _| {
                stage.view_mut(app)?.content_in(1)?.set_flat(true);
                Ok(())
            },
            check: |stage, app| match pixels(stage, app, 1)? {
                Values::Rgba8(_) => Ok(()),
                Values::Gray(_) => Err("no colours".into()),
            },
        }),
        Box::new(Same),
        Box::new(Act {
            name: "top-moved-by-hand",
            begin: |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                let view = stage.view_mut(app)?;
                view.content_in(1)?.set_flat(false);
                view.over_in(1, |over| over.moved = [-20.0, 0.0, 0.0])
            },
            check: |stage, app| {
                // The window of before it was flattened, on another image than the first.
                let [beside, back] = [0, 1].map(|i| {
                    let content = content(stage, app, i).ok()?;
                    content.viewport.windowing().map(|w| w.window)
                });
                expect("window", &[back], &[beside])
            },
        }),
        Box::new(Pixels),
        Box::new(Act {
            name: "pet-twice",
            begin: |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                let id = stage.view.ok_or("no open study")?;
                let pet = series(stage, app, "PET")?;
                app.with_view(id, |v, s| {
                    (0..2).for_each(|tile| v.show_series(tile, pet, s))
                });
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "values-of-the-file",
            begin: |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.apply_to_all(&Command::GoTo(18));
                view.content_in(1)?.in_file_unit(true);
                Ok(())
            },
            check: |stage, app| {
                let units = [0, 1].map(|i| {
                    let header = content(stage, app, i).ok()?.header()?;
                    Some(header.suv_factor.is_some())
                });
                expect("SUV", &units, &[Some(true), Some(false)])
            },
        }),
        Box::new(CloseStudy { then_all: false }),
    ]
}

/// How the patient has moved between the series, and what the contrast adds, as in
/// `make_test_data`.
const STEPPED: [f64; 3] = [3.0, -2.0, 4.0];
const ENHANCED: f32 = 290.0;

/// One series less another one, and what becomes of the changed images.
fn legs() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            place: 3,
            layout: Some((1, 2)),
            name: "legs".into(),
        }),
        Box::new(Act {
            name: "contrast-twice",
            begin: |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                let id = stage.view.ok_or("no open study")?;
                let with = series(stage, app, "With contrast")?;
                app.with_view(id, |v, s| {
                    (0..2).for_each(|tile| v.show_series(tile, with, s))
                });
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "less-the-other-series",
            begin: |stage, app, _| {
                let id = stage.view.ok_or("no open study")?;
                let without = series(stage, app, "Without contrast")?;
                stage.view_mut(app)?.apply_to_all(&Command::GoTo(9));
                app.with_view(id, |v, s| {
                    v.activate(1);
                    v.subtract_series(without, s);
                });
                stage.view_mut(app)?.over_in(1, |over| over.moved = STEPPED)
            },
            check: only_vessels,
        }),
        Box::new(Pixels),
    ];
    steps.extend(widths(false));
    steps.extend([
        Box::new(Act {
            name: "limits-of-horos",
            begin: |stage, app, _| {
                let how = crate::viewer::less::How {
                    limits: Some(viewer_engine::Limits::default()),
                    ..Default::default()
                };
                stage.view_mut(app)?.content_in(1)?.set_less(Some(how));
                Ok(())
            },
            check: |stage, app| {
                let Values::Gray(v) = pixels(stage, app, 1)? else {
                    return Err("the image has colours".into());
                };
                expect("a corner", &[v[90 * 128 + 5]], &[viewer_engine::OUTSIDE])?;
                let vessels = v.iter().filter(|v| **v == ENHANCED).count();
                expect("vessels", &[vessels > 40], &[true])
            },
        }) as Box<dyn Step>,
        Box::new(Saved(false)),
        Box::new(Act {
            name: "the-new-series",
            begin: |stage, app, _| {
                let id = stage.view.ok_or("no open study")?;
                let made = stage.view(app).ok_or("no open study")?;
                let mut made = made.series_rows().iter();
                let made = made.rfind(|r| r.description.contains("less CT"));
                let made = made.ok_or("no new series")?.id;
                app.with_view(id, |v, s| v.show_series(0, made, s));
                stage.view_mut(app)?.apply_to_all(&Command::GoTo(9));
                Ok(())
            },
            check: |stage, app| {
                let count = content(stage, app, 0)?.viewport.frame_count();
                expect("images", &[count], &[18])
            },
        }),
        Box::new(Beside("printed", FeatureTab(Kind::Print, 1), |view| {
            Some(Request::To(
                Kind::Print,
                Order::Print {
                    study: view.study,
                    shown: Some(Box::new(view.save())),
                },
            ))
        })),
        Box::new(Beside("as-jpeg", FeatureTab(Kind::Movie, 1), |view| {
            Some(Request::To(Kind::Movie, view.images(Format::Jpeg)?))
        })),
    ]);
    steps
}

/// The active image, and which values are left in it.
fn only_vessels(stage: &mut Stage, app: &mut App) -> Result<(), String> {
    let Values::Gray(v) = pixels(stage, app, 1)? else {
        return Err("the image has colours".into());
    };
    let of = |wanted: f32| v.iter().filter(|v| **v == wanted).count();
    let (vessels, nothing) = (of(ENHANCED), of(0.0));
    let outside = v.iter().filter(|v| v.is_nan()).count();
    stage.note = Some(format!(
        "{vessels} pixels of vessels, {nothing} without a difference, {outside} not covered"
    ));
    expect("all pixels", &[vessels + nothing + outside], &[v.len()])?;
    expect("vessels", &[vessels > 40], &[true])
}

/// The series on the screen becomes a new one. The first picture is while it is being saved,
/// if that takes long enough.
struct Saved(bool);

impl Step for Saved {
    fn name(&self) -> String {
        "saved-as-dicom".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let id = stage.view.ok_or("no open study")?;
        app.with_view(id, |v, s| v.save_changed(true, s));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let settled = stage.settled(app);
        let view = stage.view(app).ok_or("no open study")?;
        let rows = view.series_rows();
        let there = rows.iter().any(|r| r.description.contains("less CT"));
        match &view.saving().said {
            Some(Err(why)) => Err(why.clone()),
            Some(Ok(_)) => {
                // The card has to be drawn with it.
                let drawn = std::mem::replace(&mut self.0, true);
                Ok(drawn && settled && there)
            }
            None => Ok(false),
        }
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let view = stage.view(app).ok_or("no open study")?;
        stage.note = view.saving().said.clone().and_then(Result::ok);
        Ok(())
    }
}

/// The view on another page, made of the files.
pub(super) struct Beside(
    pub(super) &'static str,
    pub(super) FeatureTab,
    pub(super) fn(&mut StudyView) -> Option<Request>,
);

impl Step for Beside {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let view = *app.open_views().first().ok_or("no open study")?;
        let view = app.view_mut(view).ok_or("no open study")?;
        let request = (self.2)(view).ok_or("the viewer has no images")?;
        // It gives its images back while the other tab is in front.
        stage.view = None;
        stage.tab = Some(self.1);
        app.request(request);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if app.feature_window(self.1).is_none() || !stage.settled(app) {
            return Ok(false);
        }
        let kind = self.1.0;
        let done = app.with_features(|f, _| match kind {
            Kind::Print => {
                let page = f.print.pages.values().last()?;
                Some((page.settled(), page.trouble().map(str::to_owned)))
            }
            _ => {
                let page = f.movie.pages.values().last()?;
                Some((page.settled() && page.count() > 0, None))
            }
        });
        match done.flatten().ok_or("the tab is missing")? {
            (_, Some(why)) => Err(why),
            (settled, None) => Ok(settled),
        }
    }
}

pub fn series(stage: &Stage, app: &App, description: &str) -> Result<SeriesId, String> {
    let view = stage.view(app).ok_or("no open study")?;
    let id = view.series_named(description);
    id.ok_or_else(|| format!("no series {description}"))
}

pub fn content<'a>(stage: &Stage, app: &'a App, tile: usize) -> Result<&'a Content, String> {
    let view = stage.view(app).ok_or("no open study")?;
    let content = view.tiles().get(tile).and_then(|t| t.content());
    content.ok_or_else(|| "no open series".into())
}

fn pixels(stage: &Stage, app: &App, tile: usize) -> Result<Values, String> {
    let shown = content(stage, app, tile)?.shown().ok_or("no image")?;
    Ok(shown.1.frame.pixels.clone())
}

/// The middle of what is different where no vessel runs: in the right part of the image.
fn left_over(stage: &Stage, app: &App) -> Result<f64, String> {
    let Values::Gray(v) = pixels(stage, app, 1)? else {
        return Err("the image has colours".into());
    };
    let side = 384;
    let mut darkest = f64::MAX;
    let (mut sum, mut count) = (0.0, 0.0);
    for y in 100..side - 8 {
        for x in 8..side - 8 {
            let value = f64::from(v[y * side + x]);
            if x > 240 && y > 200 {
                sum += value * value;
                count += 1.0;
            }
            darkest = darkest.min(value);
        }
    }
    if darkest > 60.0 - CONTRAST {
        return Err(format!("no vessels: the darkest is {darkest}"));
    }
    Ok(f64::sqrt(sum / count))
}

/// The width and height of the screen, as they are when nothing is made smaller.
fn screen(ctx: &egui::Context) -> Result<egui::Vec2, String> {
    let size = ctx.input(|i| i.viewport().monitor_size);
    let size = size.ok_or("the size of the screen is not known")?;
    Ok(size * ctx.zoom_factor())
}

/// Another width of the window, or that of before. The screen of the machine is not as wide as
/// the widest, so everything is made smaller there instead.
/// With the panel for the 3D position, if that is wanted.
pub(super) struct Width(pub Option<f32>, pub bool, pub u32);

impl Step for Width {
    fn resizes(&self) -> bool {
        true
    }

    fn name(&self) -> String {
        match self.0 {
            Some(width) if self.1 => format!("width-{width:.0}-position"),
            Some(width) => format!("width-{width:.0}"),
            None => "width-of-before".into(),
        }
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        // The comparison of the pixels was without texts.
        app.settings_mut().viewer.annotations = true;
        stage
            .view_mut(app)?
            .apply_to_all(&Command::SetZoom(Zoom::Fit));
        let screen = screen(ctx)?;
        let width = self.0.unwrap_or(1376.0);
        let zoom = ((screen.x - 24.0) / width).min(1.0);
        ctx.set_zoom_factor(zoom);
        let height = (width * 0.6).min((screen.y - 100.0) / zoom);
        self.2 = 0;
        let size = ViewportCommand::InnerSize(vec2(width, height));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, size);
        ctx.request_repaint();
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let width = app.width_in_points();
        let wanted = self.0.unwrap_or(1376.0);
        let there = (width - wanted).abs() < 40.0;
        if !there {
            // The size was for the zoom of before.
            let height = (wanted * 0.6).min((screen(ctx)?.y - 100.0) / ctx.zoom_factor());
            let size = ViewportCommand::InnerSize(vec2(wanted, height));
            ctx.send_viewport_cmd_to(ViewportId::ROOT, size);
            ctx.request_repaint();
        }
        if there && self.2 < 10 {
            self.2 += 1;
            if self.1 && self.2 == 5 {
                stage.view_mut(app)?.show_position(true);
            }
            // The tools of the dock open, and no button is below the pointer.
            let at = ctx.content_rect().center_bottom() - vec2(0.0, 4.0);
            super::send_events(ctx, vec![egui::Event::PointerMoved(at)]);
            return Ok(false);
        }
        let zoom = ctx.zoom_factor();
        stage.note = Some(format!("{width:.0} points wide, drawn at {zoom:.2}"));
        Ok(there && stage.settled(app))
    }
}

/// The flattened fusion on the screen is the fusion beside it.
struct Same;

impl Step for Same {
    fn name(&self) -> String {
        "both-look-the-same".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        super::base::only_images(app, true);
        let view = stage.view_mut(app)?;
        view.apply_to_all(&Command::SetZoom(Zoom::Scale(1.0)));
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
        super::base::only_images(app, false);
        let picture = all.iter().find(|p| p.0 == ViewportId::ROOT);
        let picture = &picture.ok_or("no picture of the main window")?.1;
        let areas = stage.view(app).ok_or("no open study")?.expected()?;
        let [a, b] = areas.as_slice() else {
            return Err("not two images".into());
        };
        let (mut worst, mut coloured) = (0, 0);
        // One pixel of the image is one of the screen, around the middle.
        for y in -45..45_i64 {
            for x in -45..45_i64 {
                let pixel = |area: &crate::viewer::Expected, right: i64, down: i64| {
                    let [left, top, width, height] = area.place.map(i64::from);
                    let row = top + height / 2 + y + down;
                    let at = row * picture.width() as i64 + left + width / 2 + x + right;
                    picture.pixels()[at as usize].to_array()
                };
                let two = pixel(b, 0, 0);
                coloured += u32::from(two[0].abs_diff(two[2]) > 40);
                // The images can lie half a pixel of the screen apart, so it has to be between
                // the pixels around.
                let around = (-1..=1).flat_map(|d| (-1..=1).map(move |r| (r, d)));
                let around: Vec<[u8; 4]> = around.map(|(r, d)| pixel(a, r, d)).collect();
                for (i, v) in two.into_iter().enumerate() {
                    let values = around.iter().map(|p| p[i]);
                    let least = values.clone().min().unwrap_or(0);
                    let most = values.max().unwrap_or(255);
                    worst = worst
                        .max(least.saturating_sub(v))
                        .max(v.saturating_sub(most));
                }
            }
        }
        stage.note = Some(format!(
            "{coloured} coloured pixels, at most {worst} of 255 outside of those around"
        ));
        match worst {
            0..=3 if coloured > 50 => Ok(()),
            _ => Err(format!("{worst} of 255, {coloured} coloured")),
        }
    }
}
