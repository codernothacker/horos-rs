//! The settings for PET, and two series in one image by other ways than a fusion. Data: those of
//! the part "tools".

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::measure::widths;
use super::tools::{content, series};
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use crate::browser::Request;
use crate::viewer::less::Mode;
use crate::viewer::pet::{INVERTED, PetDefaults};
use eframe::egui;
use viewer_engine::{Command, Primary};
use viewer_types::Window;

type Steps = Vec<Box<dyn Step>>;
type Check = Result<(), String>;

const SOFT_TISSUE: Window = Window {
    center: 40.0,
    width: 400.0,
};

fn act(
    name: &'static str,
    begin: fn(&mut Stage, &mut App, &egui::Context) -> Check,
    check: fn(&mut Stage, &mut App) -> Check,
) -> Box<dyn Step> {
    Box::new(Act { name, begin, check })
}

fn show(stage: &Stage, app: &mut App, tiles: &[&str]) -> Check {
    let id = stage.view.ok_or("no open study")?;
    for (tile, name) in tiles.iter().enumerate() {
        let of = series(stage, app, name)?;
        app.with_view(id, |v, s| v.show_series(tile, of, s));
    }
    Ok(())
}

fn join(stage: &Stage, app: &mut App, tile: usize, mode: Mode) -> Check {
    let id = stage.view.ok_or("no open study")?;
    let pet = series(stage, app, "PET")?;
    app.with_view(id, |v, s| {
        v.activate(tile);
        v.join_series(pet, mode, s);
    });
    Ok(())
}

pub fn steps() -> Steps {
    let mut steps: Steps = vec![
        act(
            "settings-page",
            |_, app, _| {
                app.browser_request(Request::Settings);
                app.preferences.search("PET");
                Ok(())
            },
            |_, app| {
                app.preferences
                    .is_shown()
                    .then_some(())
                    .ok_or("no page".into())
            },
        ),
        act(
            "as-in-horos",
            |_, app, _| {
                app.settings_mut().viewer.pet.set_as_in_horos();
                Ok(())
            },
            |_, _| Ok(()),
        ),
        act(
            "settings-for-pet",
            |_, app, _| {
                app.preferences.close();
                app.settings_mut().viewer.pet = PetDefaults {
                    in_suv: true,
                    from: 1.0,
                    to: 9.0,
                    alone: INVERTED.into(),
                    on_top: "HotIron".into(),
                    opacity: "Logarithmic Table".into(),
                    fixed_minimum: true,
                    // These steps choose what is over what.
                    fuse: false,
                };
                Ok(())
            },
            |_, _| Ok(()),
        ),
        Box::new(OpenStudy {
            place: 1,
            layout: Some((1, 3)),
            name: "pet-by-its-settings".into(),
        }),
        act(
            "pet-and-ct",
            |stage, app, _| show(stage, app, &["PET", "PET no weight", "CT"]),
            |_, _| Ok(()),
        ),
        act(
            "alone-without-suv-and-on-top",
            |stage, app, _| {
                let id = stage.view.ok_or("no open study")?;
                for tile in 0..3 {
                    // Through the bright place. The PET has fewer images than the CT.
                    let image = [17, 17, 29][tile];
                    let view = stage.view_mut(app)?;
                    view.activate(tile);
                    let content = view.active_mut().ok_or("no images")?;
                    content.apply(Command::GoTo(image));
                    if tile == 2 {
                        content.apply(Command::SetWindowValues(SOFT_TISSUE));
                    }
                }
                let pet = series(stage, app, "PET")?;
                app.with_view(id, |v, s| v.fuse(2, pet, s));
                Ok(())
            },
            |stage, app| {
                let header = content(stage, app, 0)?.header();
                let factor = header.and_then(|h| h.suv_factor).ok_or("no SUV")?;
                let over = content(stage, app, 2)?.over();
                let look = over.and_then(|o| o.look.as_ref());
                let window = look.ok_or("no PET on the CT")?.window;
                let [low, width] = [window.center - window.width / 2.0, window.width];
                let [low, width] = [low, width].map(|v| v * factor);
                if (low - 1.0).abs() > 1e-6 || (width - 8.0).abs() > 1e-6 {
                    return Err(format!("on top from {low}, {width} wide"));
                }
                let window = |tile| {
                    let content = content(stage, app, tile)?;
                    let inverted = content.viewport.state().invert;
                    let window = content.viewport.windowing().map(|w| w.window);
                    let factor = content.header().and_then(|h| h.suv_factor);
                    let width = window.map(|w| w.width * factor.unwrap_or(1.0));
                    Ok::<_, String>((inverted, width.unwrap_or_default(), factor.is_some()))
                };
                match [window(0)?, window(1)?] {
                    [(true, width, true), (true, other, false)]
                        if (width - 8.0).abs() < 1e-6 && other > 100.0 =>
                    {
                        Ok(())
                    }
                    other => Err(format!("{other:?}")),
                }
            },
        ),
    ];
    widths(&mut steps);
    steps.extend([
        Box::new(Pixels) as Box<dyn Step>,
        act(
            "multiplied-and-in-red",
            |stage, app, _| {
                app.settings_mut().viewer.annotations = true;
                app.settings_mut().viewer.pet = PetDefaults::default();
                show(stage, app, &["CT", "CT", "CT"])
            },
            |_, _| Ok(()),
        ),
        act(
            "joined",
            |stage, app, _| {
                let view = stage.view_mut(app)?;
                view.apply_to_all(&Command::GoTo(29));
                view.apply_to_all(&Command::SetWindowValues(SOFT_TISSUE));
                join(stage, app, 0, Mode::Times)?;
                join(stage, app, 1, Mode::Colour(Primary::Red, None))?;
                join(stage, app, 2, Mode::Colour(Primary::Green, None))
            },
            |stage, app| {
                let color = |tile| {
                    let shown = content(stage, app, tile)?.shown();
                    let joined = shown.filter(|(_, f)| f.header.joined.is_some());
                    let joined = joined.ok_or(format!("no other series in tile {tile}"))?;
                    Ok::<_, String>(joined.1.header.color)
                };
                match [color(0)?, color(1)?, color(2)?] {
                    [false, true, true] => Ok(()),
                    other => Err(format!("{other:?}")),
                }
            },
        ),
    ]);
    widths(&mut steps);
    steps.push(Box::new(Pixels));
    steps.push(Box::new(CloseStudy { then_all: false }));
    steps
}
