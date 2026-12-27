//! The chapters: what each step says, what it is about, and when it is done. Only data, so that
//! a text or a step can be changed without knowing the rest.

use super::facts::Facts;
use super::words::Hint;
use crate::volume3d::Mode;
use viewer_roi_tools::Tool;

/// A control or an area: the name of the toolbar or window, and that of the thing in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub bar: &'static str,
    pub key: &'static str,
}

const fn on(bar: &'static str, key: &'static str) -> Target {
    Target { bar, key }
}

/// Names for what is in no toolbar.
pub const LIST: &str = "studies";
pub const PAGE: &str = "page";
pub const VIEWER: &str = "dock";
pub const MPR: &str = crate::mpr::bar::NAME;
pub const VOLUME: &str = crate::volume3d::bar::NAME;
pub const KEYS: &str = "keys";
/// The images themselves, in the viewer, in MPR and in 3D.
pub const IMAGES: &str = "images";

/// What has to be in front for a step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum At {
    #[default]
    Anywhere,
    List,
    /// The list with one page for each patient.
    Patients,
    Viewer,
    /// Two studies beside each other.
    Pair,
    Mpr,
    Volume,
    /// The page with the keys.
    Keys,
}

pub struct Step {
    pub title: &'static str,
    /// With `{Window}`, `{Move}` and `{Zoom}` for how one drags, see `words.rs`.
    pub text: &'static str,
    pub hints: &'static [Hint],
    /// An entry of the menus that does the same, for when the control is not to be seen.
    pub find: Option<&'static str>,
    pub target: Option<Target>,
    pub at: At,
    /// How it was when the step began, and how it is now.
    pub done: fn(&Facts, &Facts) -> bool,
}

pub struct Chapter {
    /// In the file with the progress, so it never changes.
    pub id: &'static str,
    pub name: &'static str,
    pub minutes: u8,
    pub steps: &'static [Step],
    /// Said at its end.
    pub end: &'static str,
}

pub fn chapter(id: &str) -> Option<usize> {
    CHAPTERS.iter().position(|c| c.id == id)
}

const fn hint(text: &'static str, keys: &'static [&'static str]) -> Hint {
    Hint { text, keys }
}

fn turned(a: [f64; 3], b: [f64; 3], degrees: f64) -> bool {
    let dot: f64 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    dot < degrees.to_radians().cos()
}

fn far(a: &[f64], b: &[f64]) -> f64 {
    let sum: f64 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    sum.sqrt()
}

pub const CHAPTERS: &[Chapter] = &[
    Chapter {
        id: "list",
        name: "Study list and import",
        minutes: 2,
        steps: &[
            Step {
                title: "Bring in a study",
                text: "Click \"Import\" and choose \"Import Folder\u{2026}\". To practise you need \
                       no folder: a second made-up study comes in at once.",
                hints: &[hint("Files can be chosen with {} as well.", &["import"])],
                find: Some("Import Folder\u{2026}"),
                target: Some(on(LIST, "import")),
                at: At::List,
                done: |a, b| b.reports > a.reports,
            },
            Step {
                title: "Read the report",
                text: "After each import a report says how many images were read, and what was \
                       wrong with others. Close it.",
                hints: &[],
                find: None,
                target: Some(on(LIST, "report")),
                at: At::List,
                done: |_, b| !b.report,
            },
            Step {
                title: "Find a patient",
                text: "Type the beginning of a name into the search field, here \"prac\". The list \
                       follows while you type. Other words work too, such as the patient ID or \
                       what was examined.",
                hints: &[hint("{} goes to the field.", &["list.search"])],
                find: None,
                target: Some(on(LIST, "search")),
                at: At::List,
                done: |a, b| b.ready && b.search.len() > 2 && a.search != b.search,
            },
            Step {
                title: "Patients or table",
                text: "\"Patients\" shows each patient once, with a page. \"Table\" shows each \
                       study in a line, with columns to sort by. Choose the other view.",
                hints: &[],
                find: None,
                target: Some(on(LIST, "view")),
                at: At::List,
                done: |a, b| a.table != b.table,
            },
            Step {
                title: "Open a study",
                text: "Double-click the patient or the study in the list.",
                hints: &[hint("{} opens what is selected.", &["list.open"])],
                find: None,
                target: Some(on(LIST, "rows")),
                at: At::List,
                done: |_, b| b.front == At::Viewer && b.ready,
            },
        ],
        end: "You can bring in studies, find them and open them.",
    },
    Chapter {
        id: "view",
        name: "Looking at images",
        minutes: 3,
        steps: &[
            Step {
                title: "Go through the images",
                text: "Turn the mouse wheel over the image, until you are five images further.",
                hints: &[hint(
                    "With the keyboard: {}.",
                    &["image.before", "image.next"],
                )],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Viewer,
                done: |a, b| matches!((&a.view, &b.view), (Some(a), Some(b)) if a.image.abs_diff(b.image) >= 5),
            },
            Step {
                title: "Change WL/WW",
                text: "{Window} over the image. To the right the window gets wider, and up raises \
                       the level.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Viewer,
                done: |a, b| {
                    matches!((&a.view, &b.view), (Some(a), Some(b))
                        if far(&a.window, &b.window) > 0.05 * a.window[1].abs())
                },
            },
            Step {
                title: "Choose a ready window",
                text: "Click \"Contrast\" at the bottom. Above it are ready windows by name. Choose \
                       one of them, for example the one for bone. \"WL/WW\" beside them has more.",
                hints: &[hint(
                    "The first ones have keys: {}.",
                    &["window.1", "window.2", "window.3"],
                )],
                find: Some("Window Width & Level"),
                target: Some(on(VIEWER, "contrast")),
                at: At::Viewer,
                done: |a, b| {
                    matches!((&a.view, &b.view), (Some(a), Some(b))
                        if b.ready_window && far(&a.window, &b.window) > 1.0)
                },
            },
            Step {
                title: "Zoom",
                text: "{Zoom} over the image, up or down.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Viewer,
                done: |a, b| {
                    matches!((&a.view, &b.view), (Some(a), Some(b))
                        if (b.zoom / a.zoom).ln().abs() > 0.1)
                },
            },
            Step {
                title: "Move the image",
                text: "{Move} over the image.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Viewer,
                done: |a, b| {
                    matches!((&a.view, &b.view), (Some(a), Some(b))
                        if a.image == b.image && far(&a.center, &b.center) > 4.0)
                },
            },
            Step {
                title: "Back to the beginning",
                text: "\"Reset\" shows the whole image again, with the window of the file. It is \
                       above the dock while \"Zoom\" or \"Move\" is chosen there.",
                hints: &[hint("Faster: press {}.", &["reset"])],
                find: Some("Reset"),
                target: Some(on(VIEWER, "zoom")),
                at: At::Viewer,
                done: |_, b| b.view.as_ref().is_some_and(|v| v.is_reset),
            },
            Step {
                title: "Several tiles",
                text: "Click \"Windows\" at the top right and choose two or more tiles. You can \
                       drag a series from the left onto each tile.",
                hints: &[hint("Two tiles: press {}.", &["layout.2"])],
                find: Some("Windows Tiling"),
                target: Some(on(VIEWER, "windows")),
                at: At::Viewer,
                done: |_, b| b.view.as_ref().is_some_and(|v| v.tiles > 1),
            },
            Step {
                title: "One image alone",
                text: "Double-click an image. It gets all the room. Double-click it again, and all \
                       tiles are back.",
                hints: &[hint("{} brings the tiles back, too.", &["back"])],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Viewer,
                done: |a, b| matches!((&a.view, &b.view), (Some(a), Some(b)) if a.alone != b.alone),
            },
        ],
        end: "You know the wheel, WL/WW, zoom and tiles.",
    },
    Chapter {
        id: "measure",
        name: "Measuring and ROIs",
        minutes: 3,
        steps: &[
            Step {
                title: "Take the length tool",
                text: "Click \"Length\" at the bottom. The tool in your hand is white.",
                hints: &[hint("Or press {}.", &["roi.length"])],
                find: Some("Length"),
                target: Some(on(VIEWER, "length")),
                at: At::Viewer,
                done: |_, b| b.tool() == Some(Tool::Length),
            },
            Step {
                title: "Measure a distance",
                text: "Press the left mouse button at one end, for example of the heart, drag to \
                       the other end and let go. The length stands beside the line.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Viewer,
                done: |a, b| b.lengths() > a.lengths(),
            },
            Step {
                title: "Correct it",
                text: "Drag one end of the line to another place. The tool may stay in your hand.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Viewer,
                done: |a, b| {
                    matches!((&a.view, &b.view), (Some(a), Some(b))
                        if a.shapes.len() == b.shapes.len() && a.shapes != b.shapes)
                },
            },
            Step {
                title: "Mean value of a region",
                text: "Click \"Oval\" at the bottom and drag over a part of the image. Mean, \
                       deviation and area stand beside it.",
                hints: &[hint("Or press {} for the tool.", &["roi.oval"])],
                find: Some("Oval"),
                target: Some(on(VIEWER, "oval")),
                at: At::Viewer,
                done: |a, b| b.ovals() > a.ovals(),
            },
            Step {
                title: "Delete an ROI",
                text: "Click the edge of an ROI to select it, and press Delete. Undo brings it \
                       back.",
                hints: &[hint("Undo is {}.", &["undo"])],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Viewer,
                done: |a, b| {
                    matches!((&a.view, &b.view), (Some(a), Some(b))
                        if b.shapes.len() < a.shapes.len())
                },
            },
            Step {
                title: "Put the tool away",
                text: "Click the white tool at the bottom once more. The mouse then does again \
                       what it did before.",
                hints: &[hint("Or press {}.", &["back"])],
                find: None,
                target: Some(on(VIEWER, "oval")),
                at: At::Viewer,
                done: |_, b| b.view.is_some() && b.tool().is_none(),
            },
        ],
        end: "ROIs are saved with the study by themselves.",
    },
    Chapter {
        id: "mpr",
        name: "MPR",
        minutes: 4,
        steps: &[
            Step {
                title: "Open MPR",
                text: "Click \"2D/3D\" at the bottom and choose \"3D MPR\".",
                hints: &[hint("Or press {}.", &["menu.mpr"])],
                find: Some("3D MPR"),
                target: Some(on(VIEWER, "volume")),
                at: At::Viewer,
                done: |_, b| b.front == At::Mpr && b.planes.is_some(),
            },
            Step {
                title: "Go through a plane",
                text: "Turn the mouse wheel over one of the three views. The lines in the other \
                       two show where this plane is.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "mpr")),
                at: At::Mpr,
                done: |a, b| {
                    matches!((&a.planes, &b.planes), (Some(a), Some(b))
                        if far(&a.cross, &b.cross) > 5.0)
                },
            },
            Step {
                title: "Move the crossing lines",
                text: "Point at the place where the lines cross, and drag it to another place. \
                       All three views go there.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "mpr")),
                at: At::Mpr,
                done: |a, b| {
                    // The wheel changes one direction only.
                    matches!((&a.planes, &b.planes), (Some(a), Some(b))
                        if (0..3).filter(|i| (a.cross[*i] - b.cross[*i]).abs() > 2.0).count() > 1)
                },
            },
            Step {
                title: "Turn a plane",
                text: "Point at a line away from the crossing, and drag it around. The view that \
                       belongs to the line becomes oblique.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "mpr")),
                at: At::Mpr,
                done: |a, b| {
                    matches!((&a.planes, &b.planes), (Some(a), Some(b))
                        if (0..3).any(|i| turned(a.normals[i], b.normals[i], 3.0)))
                },
            },
            Step {
                title: "Thicker slabs",
                text: "Click \"Thick Slab\" at the bottom and move the slider. MIP shows vessels \
                       well, and Mean gives less noise.",
                hints: &[],
                find: None,
                target: Some(on(MPR, "Thick Slab")),
                at: At::Mpr,
                done: |a, b| {
                    matches!((&a.planes, &b.planes), (Some(a), Some(b))
                        if b.slab > 1.0 && (a.slab - b.slab).abs() > 0.5)
                },
            },
            Step {
                title: "Straight again",
                text: "Click \"Reset\". The planes are straight and thin again.",
                hints: &[hint("Or press {}.", &["mpr.reset"])],
                find: None,
                target: Some(on(MPR, "Reset")),
                at: At::Mpr,
                done: |_, b| {
                    b.planes
                        .as_ref()
                        .is_some_and(|p| p.slab == 0.0 && p.is_straight())
                },
            },
        ],
        end: "You can place, turn and thicken the planes.",
    },
    Chapter {
        id: "volume",
        name: "3D and MIP",
        minutes: 3,
        steps: &[
            Step {
                title: "Open 3D",
                text: "Click \"2D/3D\" at the bottom and choose \"3D Volume Rendering\".",
                hints: &[hint("Or press {}.", &["menu.rendering"])],
                find: Some("3D Volume Rendering"),
                target: Some(on(VIEWER, "volume")),
                at: At::Viewer,
                done: |_, b| b.front == At::Volume && b.volume.is_some(),
            },
            Step {
                title: "Turn it",
                text: "Drag over the picture with the left mouse button. While it moves, the \
                       picture is a quick draft.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "volume")),
                at: At::Volume,
                done: |a, b| {
                    matches!((&a.volume, &b.volume), (Some(a), Some(b))
                        if turned(a.direction, b.direction, 10.0))
                },
            },
            Step {
                title: "Look from the left",
                text: "Click \"Orientations\" at the bottom and choose \"Left\". The small cube in \
                       the corner shows where you look from, and can be clicked, too.",
                hints: &[hint("Or press {}.", &["3d.side.3"])],
                find: None,
                target: Some(on(VOLUME, "Orientations")),
                at: At::Volume,
                done: |_, b| b.volume.as_ref().is_some_and(|v| v.direction[0] < -0.999),
            },
            Step {
                title: "Other tissues",
                text: "Click \"3D Presets\" at the bottom and choose another picture.",
                hints: &[],
                find: None,
                target: Some(on(VOLUME, "3D Presets")),
                at: At::Volume,
                done: |a, b| {
                    matches!((&a.volume, &b.volume), (Some(a), Some(b))
                        if a.preset != b.preset && !b.preset.is_empty())
                },
            },
            Step {
                title: "MIP",
                text: "Click \"Mode\" at the bottom and choose \"MIP\": the brightest value along \
                       each ray, as for vessels with contrast.",
                hints: &[],
                find: Some("3D MIP"),
                target: Some(on(VOLUME, "Mode")),
                at: At::Volume,
                done: |_, b| b.volume.as_ref().is_some_and(|v| v.mode == Mode::Mip),
            },
        ],
        end: "\"Reset\" at the bottom goes back to the first look.",
    },
    Chapter {
        id: "compare",
        name: "Comparing two studies",
        minutes: 2,
        steps: &[
            Step {
                title: "Open both studies",
                text: "The page of a patient who was here before has the button \"Compare with\" \
                       and a date, beside \"Open\" of the newest study. Click it.",
                hints: &[],
                find: None,
                target: Some(on(PAGE, "compare")),
                at: At::Patients,
                done: |_, b| b.front == At::Pair && b.other.is_some() && b.ready,
            },
            Step {
                title: "Go through both",
                text: "Turn the mouse wheel over one study. The other one goes to the same place \
                       of the body. Its slices may be thicker, so it moves less often.",
                hints: &[],
                find: None,
                target: Some(on(IMAGES, "viewer")),
                at: At::Pair,
                done: |a, b| {
                    let moved = matches!((&a.view, &b.view), (Some(a), Some(b))
                        if a.image.abs_diff(b.image) >= 3);
                    moved && a.other != b.other
                },
            },
            Step {
                title: "Find the round spot",
                text: "In the right lung, which is at the left of the image, a round spot has \
                       grown. Go to it in both studies and measure it with \"Length\".",
                hints: &[hint("{} takes the tool.", &["roi.length"])],
                find: Some("Length"),
                target: Some(on(VIEWER, "length")),
                at: At::Pair,
                done: |a, b| b.lengths() > a.lengths(),
            },
        ],
        end: "The menu \"Link\" at the top right says what else the other study follows.",
    },
    Chapter {
        id: "keep",
        name: "Key images, export, print",
        minutes: 2,
        steps: &[
            Step {
                title: "Mark a key image",
                text: "Click \"Key Image\" at the bottom. The image gets a mark, and can be found \
                       again quickly.",
                hints: &[hint("Or press {}.", &["key_image"])],
                find: Some("Key Image"),
                target: Some(on(VIEWER, "key")),
                at: At::Viewer,
                done: |a, b| matches!((&a.view, &b.view), (Some(a), Some(b)) if a.keys != b.keys),
            },
            Step {
                title: "Images as files",
                text: "Open the command search, type \"jpeg\" and press Enter. The page asks which \
                       images you want, and whether names stand on them.",
                hints: &[
                    hint("The search opens with {}.", &["search"]),
                    hint("Directly: {}.", &["jpeg"]),
                ],
                find: Some("Export to JPEG\u{2026}"),
                target: Some(on(VIEWER, "search")),
                at: At::Viewer,
                done: |_, b| b.exports,
            },
            Step {
                title: "Print",
                text: "Open the print page the same way, with the word \"print\". It shows the \
                       paper first. Nothing is printed before you say so there.",
                hints: &[hint("Directly: {}.", &["print"])],
                find: Some("Print\u{2026}"),
                target: Some(on(VIEWER, "search")),
                at: At::Viewer,
                done: |_, b| b.prints,
            },
        ],
        end: "The same pages take pictures from MPR and 3D, too.",
    },
    Chapter {
        id: "horos",
        name: "For people from Horos",
        minutes: 2,
        steps: &[
            Step {
                title: "The menus of Horos",
                text: "The menus and their words are those of Horos. Press Alt alone to show the \
                       menu bar, and once more to hide it.",
                hints: &[],
                find: Some("Always Show the Menu Bar"),
                target: None,
                at: At::Anywhere,
                done: |a, b| a.menu_bar != b.menu_bar,
            },
            Step {
                title: "Find any function",
                text: "The command search finds each function by the word that you know from \
                       Horos, such as \"thick slab\" or \"ROI Manager\". Open it.",
                hints: &[hint("It opens with {}.", &["search"])],
                find: None,
                target: Some(on(VIEWER, "search")),
                at: At::Viewer,
                done: |_, b| b.searches,
            },
            Step {
                title: "Keys as in Horos",
                text: "The keys differ a little from Horos. On this page every key can be changed. \
                       \"Keys as in Horos\" changes all of the viewer at once. Click it and agree.",
                hints: &[],
                find: Some("Keyboard Shortcuts\u{2026}"),
                target: Some(on(KEYS, "horos")),
                at: At::Keys,
                done: |_, b| b.keys_of_horos,
            },
        ],
        end: "These keys hold for the practice window only. For your work, choose them once more \
              in the main program: menu \"Window\", \"Keyboard Shortcuts\u{2026}\".",
    },
];
