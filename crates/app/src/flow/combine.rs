//! Several images in one: thick slabs, and PET over CT. Data: those of the MPR part.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::viewer::{Act, expect};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{self, FeatureTab, Kind, Planes, Request};
use crate::mpr::look::CLUTS;
use crate::timing::Action;
use crate::viewer::fusion::Laid;
use crate::viewer::slab::Slab;
use crate::viewer::{Content, State, ViewId};
use eframe::egui;
use std::cell::RefCell;
use std::rc::Rc;
use viewer_engine::{CancelToken, Command, FrameSource, Refusal, SlabKind, Zoom};
use viewer_mpr::View;
use viewer_roi_tools::Tool;
use viewer_types::Pixels as Values;

/// Where the PET has its hot sphere, and how hot it is, as in `make_test_data`.
const HOT: [f64; 3] = [30.0, -10.0, 60.0];
const HOT_SUV: f64 = 8.0;
/// Images of the slabs.
const IMAGES: usize = 8;
/// The first of them, from 0.
const FIRST: usize = 25;

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            place: 3,
            layout: Some((2, 2)),
            name: "shapes".into(),
        }),
        // The same images alone and as each kind of slab.
        Box::new(Act {
            name: "four-kinds",
            begin: |stage, app, _| {
                let series = series(stage, app, "Straight")?;
                let id = stage.view.ok_or("no open study")?;
                app.with_view(id, |v, s| {
                    (0..4).for_each(|tile| v.show_series(tile, series, s))
                });
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "slabs",
            begin: |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.apply_to_all(&Command::GoTo(FIRST));
                for (tile, kind) in SlabKind::ALL.into_iter().enumerate() {
                    view.slab_in(
                        tile + 1,
                        Some(Slab {
                            kind,
                            images: IMAGES,
                        }),
                    )?;
                }
                Ok(())
            },
            check: values,
        }),
        Box::new(Pixels),
        Box::new(Act {
            name: "roi-on-a-slab",
            begin: |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                let view = stage.view_mut(app)?;
                view.apply_to_all(&Command::SetZoom(Zoom::Fit));
                view.activate(2);
                view.rois_mut().set_tool(Some(Tool::Oval));
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Roi),
        Box::new(Act {
            name: "end-of-the-series",
            begin: |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.rois_mut().set_tool(None);
                view.apply_to_all(&Command::GoTo(55));
                Ok(())
            },
            check: |stage, app| {
                let facts = content(stage, app, 2)?.slab_shown().ok_or("no slab")?;
                expect("images", &[facts.images, facts.wanted], &[4, IMAGES])
            },
        }),
    ];
    steps.push(Box::new(Act {
        name: "missing-images",
        begin: |stage, app, _| {
            let series = series(stage, app, "Two slices missing")?;
            let id = stage.view.ok_or("no open study")?;
            app.with_view(id, |v, s| v.show_series(2, series, s));
            Ok(())
        },
        check: |_, _| Ok(()),
    }));
    steps.push(Box::new(Act {
        name: "no-slab-over-missing-images",
        begin: |stage, app, _| {
            let view = stage.view_mut(app)?;
            view.activate(2);
            view.apply(Command::GoTo(FIRST));
            let kind = SlabKind::Max;
            view.slab_in(
                2,
                Some(Slab {
                    kind,
                    images: IMAGES,
                }),
            )
        },
        check: |stage, app| match content(stage, app, 2)?.state() {
            State::Failed(why) if why.contains("uneven") => Ok(()),
            state => Err(format!("{state:?}")),
        },
    }));
    steps.push(Box::new(CloseStudy { then_all: false }));
    steps.extend(fusion());
    steps
}

fn fusion() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![
        Box::new(OpenStudy {
            // They are sorted by name.
            place: 1,
            layout: Some((1, 2)),
            name: "pet-and-ct".into(),
        }),
        // The CT alone, and with the PET on top.
        Box::new(Act {
            name: "ct-twice",
            begin: |stage, app, _| {
                let series = series(stage, app, "CT")?;
                let id = stage.view.ok_or("no open study")?;
                app.with_view(id, |v, s| {
                    (0..2).for_each(|tile| v.show_series(tile, series, s))
                });
                Ok(())
            },
            check: |_, _| Ok(()),
        }),
        Box::new(Act {
            name: "fusion",
            begin: |stage, app, _| {
                fuse(stage, app, "PET")?;
                let content = content(stage, app, 1)?;
                let at = content.geometry();
                let near = |z: f64| (z - HOT[2]).abs();
                let places = at.slices.iter().enumerate();
                let places =
                    places.filter_map(|(i, s)| Some((i, near(s.as_ref()?.plane.origin[2]))));
                let hot = places
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .ok_or("no images")?
                    .0;
                stage.view_mut(app)?.apply_to_all(&Command::GoTo(hot));
                Ok(())
            },
            check: |stage, app| {
                expect("fusion", &[laid(stage, app)?], &[Laid::Shown])?;
                let over = content(stage, app, 1)?.over().ok_or("no fusion")?;
                let volume = over.volume().ok_or("no volume")?;
                let suv = volume.sample(HOT).and_then(|s| s.suv).ok_or("no SUV")?;
                if (suv - HOT_SUV).abs() > 0.05 {
                    return Err(format!("SUV {suv} instead of {HOT_SUV}"));
                }
                stage.note = Some(format!("SUV {suv:.2} in the hot sphere"));
                Ok(())
            },
        }),
        Box::new(Pixels),
        Box::new(Act {
            name: "fusion-with-other-colours",
            begin: |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.activate(1);
                view.apply(Command::SetZoom(Zoom::Scale(6.0)));
                view.apply(Command::Rotate(0.3));
                view.apply(Command::FlipHorizontal);
                let kind = SlabKind::Mean;
                view.slab_in(1, Some(Slab { kind, images: 3 }))?;
                view.over_in(1, |over| {
                    over.opacity = 0.8;
                    if let Some(look) = &mut over.look {
                        look.clut = CLUTS.offered().last().map_or(0, |c| c.0);
                        look.by_value = false;
                        look.window.width /= 2.0;
                    }
                })
            },
            check: |stage, app| expect("fusion", &[laid(stage, app)?], &[Laid::Shown]),
        }),
        Box::new(Pixels),
    ];
    steps.push(Box::new(Act {
        name: "the-tools",
        begin: |stage, app, _| {
            // A narrow window has some of them in its menu.
            let tools = ["contrast", "volume", "fusion", "slab"];
            app.settings_mut().viewer.dock.items = Some(tools.map(str::to_owned).into());
            app.settings_mut().viewer.annotations = true;
            stage.view_mut(app)?.activate(1);
            Ok(())
        },
        check: |_, _| Ok(()),
    }));
    let from = From2d::default();
    for (name, pixels, tab, view) in [
        ("coronal-view", "pixels-coronal", 1, Some(View::Coronal)),
        ("orthogonal-mpr", "pixels-orthogonal", 2, None),
    ] {
        let from = from.clone();
        steps.push(Box::new(OtherPlanes {
            name,
            tab,
            view,
            from,
        }));
        steps.push(super::mpr::pixels(pixels, tab));
    }
    steps.push(Box::new(Back(from)));
    steps.push(Box::new(Act {
        name: "another-frame-of-reference",
        begin: |stage, app, _| {
            app.settings_mut().viewer.dock.items = None;
            fuse(stage, app, "PET moved")
        },
        check: |stage, app| {
            let refused = Laid::Refused(Refusal::DifferentFrameOfReference);
            expect("fusion", &[laid(stage, app)?], &[refused])
        },
    }));
    steps.push(Box::new(Act {
        name: "fused-by-choice",
        begin: |stage, app, _| {
            stage.view_mut(app)?.accept_fusion(1);
            Ok(())
        },
        check: |stage, app| {
            let despite = Laid::Despite(Refusal::DifferentFrameOfReference);
            expect("fusion", &[laid(stage, app)?], &[despite])
        },
    }));
    steps.push(Box::new(Pixels));
    steps.push(Box::new(CloseStudy { then_all: false }));
    steps
}

/// The view with the fusion, and what it gave to MPR. It is behind that tab then, and its
/// images are not kept there.
type From2d = Rc<RefCell<Option<(ViewId, Planes)>>>;

/// As the buttons of "Orientation" and the menu do, from the tile with the fusion.
struct OtherPlanes {
    name: &'static str,
    tab: u32,
    view: Option<View>,
    from: From2d,
}

impl Step for OtherPlanes {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        if stage.view.is_some() {
            let planes = content(stage, app, 1)?.planes(None);
            *self.from.borrow_mut() = stage.view.take().map(|id| (id, planes));
        }
        let from = self.from.borrow();
        let planes = Planes {
            view: self.view,
            ..from.as_ref().ok_or("no open study")?.1.clone()
        };
        stage.tab = Some(FeatureTab(Kind::Mpr, self.tab));
        app.request(Request::To(Kind::Mpr, feature::Command::OpenPlanes(planes)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let tab = FeatureTab(Kind::Mpr, self.tab);
        Ok(app.feature_window(tab) == Some(false) && stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let from = self.from.borrow();
        let planes = &from.as_ref().ok_or("no open study")?.1;
        let scene = app.features.mpr.window(self.tab).and_then(|w| w.scene());
        let scene = scene.ok_or("the MPR window shows no volume")?;
        expect("large view", &[scene.enlarged], &[self.view])?;
        let window = planes.window.ok_or("no window")?.window;
        expect("window", &[scene.base.look.window], &[window])?;
        let over = scene.over.as_ref().ok_or("nothing over the CT")?;
        let look = Some((over.layer.look.save(), over.opacity));
        expect("look on top", &[&look], &[&planes.look_on_top])?;
        let z = scene.planes.get().crosshair()[2];
        let at = planes.at.ok_or("no place")?[2];
        if (z - at).abs() > 1e-3 || (z - HOT[2]).abs() > 1.1 {
            return Err(format!("the crosshair is at {z} instead of {at}"));
        }
        stage.note = Some(format!("crosshair at {z:.1} mm, same window levels"));
        Ok(())
    }
}

/// To the images again.
struct Back(From2d);

impl Step for Back {
    fn name(&self) -> String {
        "back-to-the-images".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.tab = None;
        stage.view = self.0.borrow().as_ref().map(|f| f.0);
        let study = stage.view_mut(app)?.study;
        app.open(study, None);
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

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        expect("fusion", &[laid(stage, app)?], &[Laid::Shown])
    }
}

fn fuse(stage: &Stage, app: &mut App, description: &str) -> Result<(), String> {
    let series = series(stage, app, description)?;
    let id = stage.view.ok_or("no open study")?;
    app.with_view(id, |v, s| v.fuse(1, series, s));
    Ok(())
}

fn laid(stage: &Stage, app: &App) -> Result<Laid, String> {
    let cells = content(stage, app, 1)?.cells();
    let slice = cells.first().and_then(|c| c.slice()).ok_or("no fusion")?;
    Ok(slice.laid())
}

fn series(stage: &Stage, app: &App, description: &str) -> Result<viewer_library::SeriesId, String> {
    let view = stage.view(app).ok_or("no open study")?;
    let id = view.series_named(description);
    id.ok_or_else(|| format!("no series {description}"))
}

fn content<'a>(stage: &Stage, app: &'a App, tile: usize) -> Result<&'a Content, String> {
    let view = stage.view(app).ok_or("no open study")?;
    let content = view.tiles().get(tile).and_then(|t| t.content());
    content.ok_or_else(|| "no open series".into())
}

/// Every value on the screen against those in the files.
fn values(stage: &mut Stage, app: &mut App) -> Result<(), String> {
    let source = crate::films::source();
    let mut images = Vec::new();
    for i in FIRST..FIRST + IMAGES {
        let entry = content(stage, app, 0)?.key_images.entry(i);
        let entry = entry.ok_or("no such image")?;
        let frame = source.decode(&entry.source, &CancelToken::default());
        match frame.map_err(|e| e.to_string())?.frame.pixels {
            Values::Gray(v) => images.push(v),
            Values::Rgba8(_) => return Err("the image has colours".into()),
        }
    }
    for (tile, kind) in SlabKind::ALL.into_iter().enumerate() {
        let shown = content(stage, app, tile + 1)?.shown().ok_or("no image")?.1;
        let Values::Gray(shown) = &shown.frame.pixels else {
            return Err("the slab has colours".into());
        };
        for (i, v) in shown.iter().enumerate() {
            let all = images.iter().map(|p| f64::from(p[i]));
            let wanted = match kind {
                SlabKind::Mean => all.sum::<f64>() / IMAGES as f64,
                SlabKind::Max => all.fold(f64::MIN, f64::max),
                SlabKind::Min => all.fold(f64::MAX, f64::min),
            };
            if *v != wanted as f32 {
                return Err(format!("{kind:?}: {v} instead of {wanted} at {i}"));
            }
        }
        if shown.len() != images[0].len() {
            return Err("the slab has another size".into());
        }
    }
    stage.note = Some(format!("three slabs of {IMAGES} images equal the files"));
    Ok(())
}

/// Around the hot sphere, whose values are in some of the images only.
struct Roi;

impl Step for Roi {
    fn name(&self) -> String {
        "values-of-the-slab".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let points = [[73.0, 41.0], [80.0, 48.0]];
        let rois = stage.view_mut(app)?.rois_mut();
        rois.draw(2, Tool::Oval, &points, false)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let rois = stage.view(app).ok_or("no open study")?.rois();
        let mut kinds = Vec::new();
        for label in rois.labels() {
            let text = label.lines.join("\n");
            let slab = text.contains("Thick slab, ");
            if slab != (label.tile > 0) {
                return Err(format!("in view {}: {text}", label.tile + 1));
            }
            kinds.push(label.tile);
        }
        kinds.sort_unstable();
        expect("views with values", &kinds, &[0, 1, 2, 3])
    }
}
