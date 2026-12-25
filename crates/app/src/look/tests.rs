use super::search::{functions, key, press, sub};
use super::widgets::{Moment, places};
use super::*;
use eframe::egui::{Button, FontFamily, RawInput, Ui};

#[test]
fn names_are_readable_in_every_script() {
    let ctx = Context::default();
    ctx.set_fonts(fonts());
    let mut output = ctx.run_pass(RawInput::default(), |ctx| {
        ctx.fonts_mut(|f| {
            for weight in [Weight::Medium, Weight::Semi, Weight::Bold] {
                let font = text(BODY, weight);
                // The last three only come from the system.
                for words in ["Müller 1.5 T", "Ελένη", "Иванов", "−3 °C ± µ"] {
                    assert!(f.has_glyphs(&font, words), "{weight:?} {words}");
                }
            }
            let mut width = |weight| {
                let font = text(TITLE, weight);
                "Weight"
                    .chars()
                    .map(|c| f.glyph_width(&font, c))
                    .sum::<f32>()
            };
            assert!(width(Weight::Medium) < width(Weight::Bold));
        });
        assert_ne!(text(BODY, Weight::Bold).family, FontFamily::Proportional);
    });
    output.textures_delta.clear();
}

#[test]
fn text_on_glass_is_readable_above_white() {
    let part = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let light = |c: Color32| 0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b());
    let ground = Color32::WHITE.blend(glass());
    for color in [INK, DIM, WARN].into_iter().chain(STUDIES) {
        let ratio = (light(color) + 0.05) / (light(ground) + 0.05);
        assert!(ratio >= 4.5, "{color:?}: {ratio}");
    }
}

fn menus(ui: &mut Ui, pressed: &mut Vec<&'static str>) {
    sub(ui, "File", |ui| {
        if ui
            .add(Button::new("Open").shortcut_text(key("Ctrl+O")))
            .clicked()
        {
            pressed.push("Open");
        }
        sub(ui, "Export", |ui| {
            if ui.radio(true, "Film 3").clicked() {
                pressed.push("Film 3");
            }
        });
        ui.add_enabled_ui(false, |ui| {
            if ui.button("Delete").clicked() {
                pressed.push("Delete");
            }
        });
    });
}

#[test]
fn a_function_is_found_in_the_menus_and_done() {
    let mut pressed = Vec::new();
    let all = functions(|ui| menus(ui, &mut pressed));
    assert!(pressed.is_empty());
    let names: Vec<_> = all.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Open", "Film 3", "Delete"]);
    assert_eq!((all[0].keys.as_str(), all[1].keys.as_str()), ("Ctrl+O", ""));
    assert_eq!(all[1].menus, ["File", "Export"]);
    assert_eq!(all[1].on, Some(true));
    assert!(!all[2].enabled);
    let ctx = Context::default();
    for f in &all {
        let mut output = ctx.run_pass(RawInput::default(), |ctx| {
            press(ctx, f, |ui| menus(ui, &mut pressed));
        });
        output.textures_delta.clear();
    }
    assert_eq!(pressed, ["Open", "Film 3"]);
}

#[test]
fn studies_on_the_timeline_do_not_cover_each_other() {
    let moment = |place| Moment {
        when: String::new(),
        what: String::new(),
        place,
        color: REST,
        chosen: false,
        away: false,
    };
    let at = |of: &[f32], width| {
        let moments: Vec<_> = of.iter().map(|p| moment(*p)).collect();
        places(&moments, &vec![100.0; of.len()], width)
    };
    assert_eq!(at(&[0.0, 0.5, 1.0], 500.0), [0.0, 200.0, 400.0]);
    assert_eq!(at(&[0.0, 0.98, 1.0], 500.0), [0.0, 300.0, 400.0]);
    // Without enough room.
    assert_eq!(at(&[0.0, 0.5, 1.0], 250.0)[0], 0.0);
}
