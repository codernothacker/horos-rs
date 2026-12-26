//! Another series on top in the 3D window: PET on CT. Data: `examples/make_test_data/mpr.rs`.
//! Where the hot sphere of the PET must be follows from the numbers in the files alone.

use super::fly::Size;
use super::volume3d::{
    Do, Drag, FULL_LIMIT, Pick, Pixels, Save, Steps, Work, no_draft, open, scene, series, steps_of,
};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::volume3d::{Mode, Scene, Side, Window, show_fusion};
use eframe::egui::{self, ViewportId};
use std::time::Duration;
use viewer_render::ViewFrom;
use viewer_types::Window as Levels;

const TAB: u32 = 1;
/// Middle of the hot sphere in the PET, and of the CT: 59 slices from 2 to 118 mm.
const HOT: [f64; 3] = [30.0, -10.0, 60.0];
const MIDDLE: f64 = 60.0;
/// SUV 1 in Bq/ml.
const SUV: f64 = 5000.0;

pub fn steps() -> Steps {
    let look = |name: &str, work: Work| -> Box<dyn Step> {
        let name = name.to_owned();
        Box::new(Do {
            name,
            tab: TAB,
            work,
        })
    };
    let equal = |name| -> Box<dyn Step> {
        Box::new(Pixels {
            name,
            tab: TAB,
            right: false,
        })
    };
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    let menu = |on| -> Box<dyn Step> { Box::new(Menu(on)) };
    let hot = |name, from, wanted| -> Box<dyn Step> { Box::new(Hot { name, from, wanted }) };
    let [x, y, z] = [HOT[0], HOT[1], HOT[2] - MIDDLE];
    vec![
        size(1000.0),
        Box::new(Pick("EX-3001")),
        open("ct", TAB, "CT"),
        equal("pixels-ct-alone"),
        Box::new(Lay("pet-on-ct-mip", "PET", true)),
        look("suv-0-to-10", |s| {
            if let Some(over) = &mut s.over {
                over.look.window = Levels {
                    center: 5.0 * SUV,
                    width: 10.0 * SUV,
                };
            }
        }),
        equal("pixels-mip"),
        hot("hot-sphere-mip-front", ViewFrom::Anterior, [x, z]),
        hot("hot-sphere-mip-left", ViewFrom::Left, [y, z]),
        Box::new(Drag {
            name: "mip-drag",
            left: 40,
            drafts: 0,
        }),
        equal("pixels-after-mip-drag"),
        look("volume-rendering", |s| {
            s.mode = Mode::Volume;
            // As glass, so that the PET is seen in the body, and grey, because the PET is
            // yellow.
            s.curve.use_table(0);
            s.curve.set_window(Levels {
                center: 700.0,
                width: 600.0,
            });
        }),
        equal("pixels-volume"),
        hot("hot-sphere-volume-front", ViewFrom::Anterior, [x, z]),
        hot("hot-sphere-volume-left", ViewFrom::Left, [y, z]),
        Box::new(Drag {
            name: "volume-drag",
            left: 40,
            drafts: 0,
        }),
        equal("pixels-after-volume-drag"),
        look("perspective-and-crop", |s| {
            s.set_perspective(true);
            s.crop.on = true;
            let side = Side {
                axis: 1,
                high: false,
            };
            s.set_side(side, 0.4);
        }),
        equal("pixels-perspective-and-crop"),
        look("half-opacity", |s| {
            s.set_perspective(false);
            s.crop.on = false;
            if let Some(over) = &mut s.over {
                over.opacity = 0.5;
            }
        }),
        equal("pixels-half-opacity"),
        menu(true),
        size(1600.0),
        size(2752.0),
        size(1000.0),
        menu(false),
        Box::new(Save(TAB)),
        look("only-the-ct", Scene::remove_over),
        equal("pixels-ct-again"),
        Box::new(Lay("other-space-refused", "PET moved", false)),
        Box::new(Anyway),
        equal("pixels-by-user-choice"),
    ]
}

fn window(app: &mut App) -> Result<&mut Window, String> {
    let window = app.features.volume3d.window_mut(TAB);
    window.ok_or_else(|| "the 3D window is not there".into())
}

/// Name, description of the series, and whether it comes without a question.
struct Lay(&'static str, &'static str, bool);

impl Step for Lay {
    fn name(&self) -> String {
        self.0.into()
    }

    /// The shader for two volumes is made first.
    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let series = series(app, self.1)?;
        app.with_features(|f, cx| f.volume3d.fuse(TAB, series, cx))
            .ok_or("there is no library".into())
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
        let window = window(app)?;
        let refused = window.is_refused_on_top();
        let scene = window.scene_mut().ok_or("no volume")?;
        stage.note = Some(steps_of(scene));
        match (self.2, scene.over.is_some(), refused) {
            (true, true, false) if !scene.over_is_missing() => no_draft(scene),
            (false, false, true) => Ok(()),
            (true, ..) => Err("the series is not on top".into()),
            (false, ..) => Err("a series of another space was not refused".into()),
        }
    }
}

struct Anyway;

impl Step for Anyway {
    fn name(&self) -> String {
        "fused-by-user-choice".into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        window(app)?.fuse_anyway();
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

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let marks = scene(app, TAB)?.marks();
        let said = marks.iter().any(|m| m.contains("by user choice"));
        said.then_some(())
            .ok_or("the picture does not say that the user chose this".into())
    }
}

/// What belongs to the series on top, above the dock.
struct Menu(bool);

impl Step for Menu {
    fn name(&self) -> String {
        if self.0 {
            "fusion-menu"
        } else {
            "fusion-menu-closed"
        }
        .into()
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        show_fusion(ctx, TAB, self.0);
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
}

/// The hot sphere at its place, in mm to the right and up from the middle of the picture.
struct Hot {
    name: &'static str,
    from: ViewFrom,
    wanted: [f64; 2],
}

impl Step for Hot {
    fn name(&self) -> String {
        self.name.into()
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn limit(&self) -> Duration {
        FULL_LIMIT
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let scene = scene(app, TAB)?;
        scene.look_from(self.from);
        scene.bare = true;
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

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        pictures: &[Picture],
    ) -> Result<(), String> {
        let root = pictures.iter().find(|p| p.0 == ViewportId::ROOT);
        let picture = &root.ok_or("no picture of the main window")?.1;
        let scene = scene(app, TAB)?;
        scene.bare = false;
        let [left, top, width, height] = scene.place.map(|v| v as usize);
        let mm = scene.pixel_mm().ok_or("no scale")?;
        let (mut sum, mut n) = ([0.0; 2], 0.0);
        for y in 0..height {
            for x in 0..width {
                let c = picture.pixels()[(top + y) * picture.width() + left + x];
                // Yellow: high in the colours of the PET, and never in the grey CT.
                if c.r() > 150 && c.g() > 110 && c.b() < 90 {
                    sum = [sum[0] + x as f64 + 0.5, sum[1] + y as f64 + 0.5];
                    n += 1.0;
                }
            }
        }
        if n < 50.0 {
            return Err("nothing is hot".into());
        }
        let found = [
            (sum[0] / n - width as f64 / 2.0) * mm,
            (height as f64 / 2.0 - sum[1] / n) * mm,
        ];
        let off = (found[0] - self.wanted[0]).hypot(found[1] - self.wanted[1]);
        stage.note = Some(format!(
            "{:.2}, {:.2} mm in place of {:.2}, {:.2}: {off:.2} mm off",
            found[0], found[1], self.wanted[0], self.wanted[1]
        ));
        if off > 1.5 {
            return Err(format!("the PET is {off:.1} mm beside its place"));
        }
        Ok(())
    }
}
