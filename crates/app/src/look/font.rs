//! Instrument Sans in four weights. Letters that it does not have come from the system.

use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::{Context, FontData, FontDefinitions, FontFamily, FontId, FontTweak};
use std::sync::Arc;

/// SIL Open Font License 1.1, see `assets/InstrumentSans-OFL.txt`.
const INSTRUMENT: &[u8] = include_bytes!("../../assets/InstrumentSans.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    /// Of nearly everything.
    Medium,
    /// Names, and what is chosen.
    Semi,
    /// Titles and values.
    Bold,
}

impl Weight {
    fn family(self) -> FontFamily {
        match self {
            Self::Medium => FontFamily::Proportional,
            Self::Semi => FontFamily::Name("semi".into()),
            Self::Bold => FontFamily::Name("bold".into()),
        }
    }

    fn number(self) -> f32 {
        match self {
            Self::Medium => 500.0,
            Self::Semi => 600.0,
            Self::Bold => 700.0,
        }
    }
}

pub fn text(size: f32, weight: Weight) -> FontId {
    FontId::new(size, weight.family())
}

/// Latin, Greek and Cyrillic.
fn system() -> &'static [&'static str] {
    if cfg!(windows) {
        &[r"C:\Windows\Fonts\segoeui.ttf"]
    } else {
        &["/System/Library/Fonts/SFNS.ttf"]
    }
}

/// Of each line the first that there is: Japanese, Chinese and Korean, and signs.
fn far_east() -> &'static [&'static [&'static str]] {
    if cfg!(windows) {
        &[
            &[
                r"C:\Windows\Fonts\YuGothM.ttc",
                r"C:\Windows\Fonts\meiryo.ttc",
                r"C:\Windows\Fonts\msgothic.ttc",
            ],
            &[r"C:\Windows\Fonts\msyh.ttc", r"C:\Windows\Fonts\simsun.ttc"],
            &[r"C:\Windows\Fonts\malgun.ttf"],
            &[r"C:\Windows\Fonts\seguisym.ttf"],
        ]
    } else {
        &[
            &["/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc"],
            &["/System/Library/Fonts/Hiragino Sans GB.ttc"],
            &["/System/Library/Fonts/AppleSDGothicNeo.ttc"],
        ]
    }
}

fn read(files: &[&str]) -> Option<FontData> {
    let bytes = files.iter().find_map(|f| std::fs::read(f).ok())?;
    Some(FontData::from_owned(bytes))
}

/// `more` are for letters that neither of the first two has.
fn definitions(more: Vec<FontData>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let usual = fonts.families.get(&FontFamily::Proportional);
    let usual = usual.cloned().unwrap_or_default();
    let mut rest = Vec::new();
    let others = read(system()).into_iter().chain(more).enumerate();
    for (i, data) in others {
        let name = format!("system-{i}");
        fonts.font_data.insert(name.clone(), Arc::new(data));
        rest.push(name);
    }
    rest.extend(usual);
    for weight in [Weight::Medium, Weight::Semi, Weight::Bold] {
        let name = format!("instrument-{}", weight.number());
        let data = FontData::from_static(INSTRUMENT).tweak(FontTweak {
            coords: VariationCoords::new([(b"wght", weight.number())]),
            ..FontTweak::default()
        });
        fonts.font_data.insert(name.clone(), Arc::new(data));
        let names = std::iter::once(name).chain(rest.iter().cloned()).collect();
        fonts.families.insert(weight.family(), names);
    }
    fonts
}

/// Those that are needed at once.
pub fn fonts() -> FontDefinitions {
    definitions(Vec::new())
}

/// The files for Japanese, Chinese and Korean are large, so they are read beside the start.
/// Names in these letters appear a moment later.
pub fn more_letters(ctx: &Context) {
    let ctx = ctx.clone();
    let read_all = move || {
        let more: Vec<_> = far_east().iter().filter_map(|files| read(files)).collect();
        if !more.is_empty() {
            ctx.set_fonts(definitions(more));
            ctx.request_repaint();
        }
    };
    let thread = std::thread::Builder::new().name("fonts".into());
    if let Err(e) = thread.spawn(read_all) {
        eprintln!("the fonts of the system are not read: {e}");
    }
}
