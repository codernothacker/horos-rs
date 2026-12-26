//! Every function that has a key or can get one.

use super::Chord;
use crate::roi::TOOLS;
use eframe::egui::{Key, Modifiers};
use std::sync::LazyLock;
use viewer_roi_tools::Tool;

/// Where a key does something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// In all windows, also while something is typed.
    Everywhere,
    /// The list of studies.
    List,
    Viewer,
    Mpr,
    Cpr,
    Volume3d,
}

impl Scope {
    /// Whether the same key cannot do something else in each of them.
    pub fn meets(self, other: Self) -> bool {
        self == other || self == Self::Everywhere || other == Self::Everywhere
    }
}

#[derive(Debug, PartialEq)]
pub struct Action {
    /// In the settings, so it never changes.
    pub id: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    pub scope: Scope,
    /// Any of them.
    pub usual: Vec<Chord>,
    /// Belongs to this key for good.
    pub fixed: bool,
}

const NONE: Modifiers = Modifiers::NONE;
const COMMAND: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

/// Entries of the menu bar without a key in this program: the menus that they are in, and
/// their name there. Only words of the program, as names of studies are in menus as well.
pub const FUNCTIONS: [(&str, &[&str], &str); 34] = [
    ("menu.patient.next", &["2D Viewer"], "Next Patient"),
    ("menu.patient.before", &["2D Viewer"], "Previous Patient"),
    ("menu.mpr", &["3D Viewer"], "3D MPR"),
    ("menu.cpr", &["3D Viewer"], "3D Curved-MPR"),
    ("menu.planes", &["3D Viewer"], "2D Orthogonal MPR"),
    ("menu.mip", &["3D Viewer"], "3D MIP"),
    ("menu.rendering", &["3D Viewer"], "3D Volume Rendering"),
    ("menu.endoscopy", &["3D Viewer"], "3D Endoscopy"),
    ("menu.roi.manager", &["ROI"], "ROI Manager\u{2026}"),
    ("menu.roi.info", &["ROI"], "Display Info"),
    ("menu.roi.show", &["ROI"], "Display ROIs"),
    ("menu.roi.import", &["ROI"], "Import ROI(s)\u{2026}"),
    (
        "menu.roi.xml_selected",
        &["ROI", "Save ROIs for Horos"],
        "Export Selected ROI(s) to XML\u{2026}",
    ),
    (
        "menu.roi.xml_named",
        &["ROI", "Save ROIs for Horos"],
        "Export ROIs of this Name to XML\u{2026}",
    ),
    (
        "menu.roi.xml_series",
        &["ROI", "Save ROIs for Horos"],
        "Export All ROIs of this Series to XML\u{2026}",
    ),
    (
        "menu.roi.table",
        &["ROI"],
        "Save Values as a Table (CSV)\u{2026}",
    ),
    (
        "menu.roi.propagate",
        &["ROI"],
        "Propagate Selected ROI\u{2026}",
    ),
    (
        "menu.roi.grow",
        &["ROI"],
        "Grow Region (2D/3D Segmentation)\u{2026}",
    ),
    (
        "menu.roi.structures",
        &["ROI"],
        "Contours of Structure Sets\u{2026}",
    ),
    (
        "menu.roi.flip_horizontal",
        &["ROI"],
        "Flip Selected ROI(s) Horizontally",
    ),
    (
        "menu.roi.flip_vertical",
        &["ROI"],
        "Flip Selected ROI(s) Vertically",
    ),
    (
        "menu.roi.to_brush",
        &["ROI", "Brush ROIs"],
        "Make brushes of outlines",
    ),
    (
        "menu.roi.to_polygon",
        &["ROI", "Brush ROIs"],
        "Make polygons of brushes",
    ),
    (
        "menu.roi.only_selected",
        &["ROI", "Texts Beside ROIs"],
        "Only of Selected ROIs",
    ),
    (
        "menu.import.folder",
        &["File", "Import"],
        "Import Folder\u{2026}",
    ),
    (
        "menu.import.formats",
        &["File", "Import"],
        "Import Pictures, PDF or NIfTI\u{2026}",
    ),
    ("menu.databases", &["File"], "Databases\u{2026}"),
    (
        "menu.query_patient",
        &["Network"],
        "Query this patient on the PACS\u{2026}",
    ),
    (
        "menu.auto_query",
        &["Network"],
        "DICOM Auto Query/Retrieve\u{2026}",
    ),
    ("menu.shared", &["Network"], "Shared Libraries\u{2026}"),
    ("menu.web", &["Network"], "Web Server\u{2026}"),
    (
        "menu.control",
        &["Network"],
        "Links and Other Programs\u{2026}",
    ),
    ("menu.logs", &["Network"], "Network Logs"),
    ("menu.front", &["Window"], "Bring All to Front"),
];

/// A name for a file that stays when the order or the words change.
fn tool_id(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => "roi.select",
        Tool::Length => "roi.length",
        Tool::Arrow => "roi.arrow",
        Tool::Angle => "roi.angle",
        Tool::Cobb => "roi.cobb",
        Tool::Axis => "roi.axis",
        Tool::Perpendicular => "roi.perpendicular",
        Tool::Rect => "roi.rectangle",
        Tool::Oval => "roi.oval",
        Tool::ClosedPolygon => "roi.closed_polygon",
        Tool::OpenPolygon => "roi.open_polygon",
        Tool::Pencil => "roi.pencil",
        Tool::Point => "roi.point",
        Tool::Text => "roi.text",
        Tool::Brush => "roi.brush",
        Tool::Eraser => "roi.eraser",
        Tool::Repulsor => "roi.repulsor",
    }
}

/// Of the windows in the menu, from the first one.
pub const PRESETS: [&str; 9] = [
    "window.1", "window.2", "window.3", "window.4", "window.5", "window.6", "window.7", "window.8",
    "window.9",
];

type Line<'a> = (&'static str, &'static str, &'a [(Modifiers, Key)]);

/// The same in MPR and curved MPR.
/// In MPR and in curved MPR.
type Shared = (
    &'static str,
    &'static str,
    &'static str,
    &'static [(Modifiers, Key)],
);

const PLANES: &[Shared] = &[
    (
        "mpr.controls",
        "cpr.controls",
        "Hide or show the controls",
        &[(NONE, Key::J)],
    ),
    (
        "mpr.before",
        "cpr.before",
        "Slice before",
        &[(NONE, Key::ArrowUp), (NONE, Key::ArrowLeft)],
    ),
    (
        "mpr.next",
        "cpr.next",
        "Next slice",
        &[(NONE, Key::ArrowDown), (NONE, Key::ArrowRight)],
    ),
    (
        "mpr.before_10",
        "cpr.before_10",
        "Ten slices before",
        &[(NONE, Key::PageUp)],
    ),
    (
        "mpr.next_10",
        "cpr.next_10",
        "Ten slices on",
        &[(NONE, Key::PageDown)],
    ),
    ("mpr.invert", "cpr.invert", "Invert", &[(NONE, Key::I)]),
    ("mpr.fit", "cpr.fit", "Fit", &[(NONE, Key::F)]),
    ("mpr.reset", "cpr.reset", "Reset", &[(NONE, Key::R)]),
    (
        "mpr.play",
        "cpr.play",
        "Play or stop the times; without them the axes on or off",
        &[(NONE, Key::Space)],
    ),
    (
        "mpr.redo",
        "cpr.redo",
        "Redo",
        &[(SHIFT, Key::Z), (COMMAND, Key::Y)],
    ),
    ("mpr.undo", "cpr.undo", "Undo", &[(COMMAND, Key::Z)]),
];

const EVERYWHERE: &[Line] = &[
    ("search", "Search for any function", &[(COMMAND, Key::K)]),
    ("database", "Show Database Window", &[(COMMAND, Key::D)]),
    ("import", "Import Files\u{2026}", &[(COMMAND, Key::O)]),
    (
        "query",
        "Query / Retrieve Window\u{2026}",
        &[(COMMAND, Key::R)],
    ),
    (
        "send",
        "Export to DICOM Network Node\u{2026}",
        &[(SHIFT, Key::S)],
    ),
    ("route", "Apply Routing Rule\u{2026}", &[]),
    ("share_web", "Share with a Web Account\u{2026}", &[]),
    (
        "export",
        "Export to DICOM File(s)\u{2026}",
        &[(COMMAND, Key::E)],
    ),
    ("movie", "Export to Movie\u{2026}", &[(COMMAND, Key::S)]),
    ("jpeg", "Export to JPEG\u{2026}", &[(SHIFT, Key::E)]),
    ("png", "Export to PNG\u{2026}", &[]),
    (
        "tiff",
        "Export to TIFF\u{2026}",
        &[(COMMAND.plus(Modifiers::ALT), Key::E)],
    ),
    (
        "dicom.picture",
        "Save Image with ROIs as DICOM\u{2026}",
        &[],
    ),
    (
        "dicom.key",
        "Save as DICOM SC and Mark as Key Image\u{2026}",
        &[],
    ),
    (
        "dicom.marked",
        "Export ROI and Key Images as a DICOM Series\u{2026}",
        &[],
    ),
    ("copy", "Copy Image", &[]),
    ("copy.named", "Copy Image with the Patient's Name", &[]),
    ("show_file", "Show in the Folder\u{2026}", &[]),
    ("mail", "Send by E-mail\u{2026}", &[]),
    ("burn", "Burn\u{2026}", &[]),
    ("anonymize", "Anonymize\u{2026}", &[]),
    ("print", "Print\u{2026}", &[(COMMAND, Key::P)]),
    ("report", "Open Report\u{2026}", &[(SHIFT, Key::O)]),
    ("meta_data", "Meta-Data\u{2026}", &[(SHIFT, Key::I)]),
    ("documents", crate::documents::NAME, &[]),
    ("workspace.save", "Save Workspace State\u{2026}", &[]),
    ("workspace.load", "Load Workspace State\u{2026}", &[]),
    ("settings", "Settings\u{2026}", &[(COMMAND, Key::Comma)]),
    ("minimize", "Minimize", &[(COMMAND, Key::M)]),
    ("close", "Close Window", &[(COMMAND, Key::W)]),
    ("close_all", "Close All Viewers", &[(SHIFT, Key::W)]),
];

const IMAGES: &[Line] = &[
    (
        "series.before",
        "Previous series",
        &[(COMMAND, Key::ArrowLeft)],
    ),
    ("series.next", "Next series", &[(COMMAND, Key::ArrowRight)]),
    (
        "series.before.all",
        "Previous series in all tiles",
        &[(SHIFT, Key::ArrowLeft)],
    ),
    (
        "series.next.all",
        "Next series in all tiles",
        &[(SHIFT, Key::ArrowRight)],
    ),
    (
        "image.before",
        "Image before",
        &[(NONE, Key::ArrowUp), (NONE, Key::ArrowLeft)],
    ),
    (
        "image.next",
        "Next image",
        &[(NONE, Key::ArrowDown), (NONE, Key::ArrowRight)],
    ),
    (
        "image.before_10",
        "Ten images before",
        &[(NONE, Key::PageUp)],
    ),
    ("image.next_10", "Ten images on", &[(NONE, Key::PageDown)]),
    ("image.first", "First image", &[(NONE, Key::Home)]),
    ("image.last", "Last image", &[(NONE, Key::End)]),
    ("cine", "Play or stop", &[(NONE, Key::Space)]),
    (
        "cine.faster",
        "Play faster",
        &[(NONE, Key::Plus), (NONE, Key::Equals)],
    ),
    ("cine.slower", "Play slower", &[(NONE, Key::Minus)]),
    (
        "phase.before",
        "Phase before, of a series in time",
        &[(COMMAND, Key::ArrowUp)],
    ),
    ("phase.next", "Next phase", &[(COMMAND, Key::ArrowDown)]),
    (
        "phase.play",
        "Play or stop the phases",
        &[(Modifiers::SHIFT, Key::Space)],
    ),
    ("phase.all", "All phases side by side, or one", &[]),
    ("phase.row", "Phases, or all images in one row", &[]),
    ("key_image", "Mark as key image, or not", &[(NONE, Key::K)]),
    ("key_image.before", "Key image before", &[(NONE, Key::P)]),
    ("key_image.next", "Next key image", &[(NONE, Key::N)]),
    (
        "key_image.all",
        "All images of the series are key images",
        &[],
    ),
    (
        "key_image.none",
        "No image of the series is a key image",
        &[],
    ),
    ("key_image.rois", "Images with ROIs are key images", &[]),
    ("wheel.reversed", "Wheel the other way round, or not", &[]),
    (
        "wheel.round",
        "After the last image the first one, or not",
        &[],
    ),
    (
        "wheel.next_series",
        "After the last image the next series, or not",
        &[],
    ),
    ("status.none", "Study: no status", &[]),
    ("status.unread", "Study: unread", &[]),
    ("status.reviewed", "Study: reviewed", &[]),
    ("status.dictated", "Study: dictated", &[]),
    ("status.validated", "Study: validated", &[]),
    ("comments", "Comments\u{2026}", &[(SHIFT, Key::C)]),
    ("series.join", "Open several series as one\u{2026}", &[]),
    ("series.part", "Open a part of the series\u{2026}", &[]),
    ("series.whole", "Back to the whole series", &[]),
    (
        "split.time",
        "Split series by time, echo or b-value\u{2026}",
        &[],
    ),
    ("split.place", "Split series by place\u{2026}", &[]),
    ("split.stack", "Split series by stack\u{2026}", &[]),
    ("matrix", "Matrix of all images of the series\u{2026}", &[]),
];

const VIEW: &[Line] = &[
    ("fit", "Fit", &[(NONE, Key::F)]),
    ("actual", "100 % (pixel by pixel)", &[]),
    (
        "true_size",
        "True size in millimetres on the monitor",
        &[(SHIFT, Key::F)],
    ),
    ("monitor.calibrate", "Calibrate Monitor\u{2026}", &[]),
    ("invert", "Invert", &[(NONE, Key::I)]),
    ("flip.horizontal", "Flip left to right", &[(NONE, Key::H)]),
    ("flip.vertical", "Flip top to bottom", &[(NONE, Key::V)]),
    ("rotate.right", "Rotate clockwise", &[]),
    ("rotate.left", "Rotate counterclockwise", &[]),
    ("reset", "Reset", &[(NONE, Key::R)]),
    ("magnifier", "Magnifying glass", &[(NONE, Key::Z)]),
    ("smooth", "Smooth pixels", &[(NONE, Key::S)]),
    ("overlays", "Overlays", &[(NONE, Key::O)]),
    ("shutter", "Shutter", &[]),
    ("annotations", "Text on the images", &[]),
    ("annotations.next", "Next kind of text on the images", &[]),
    (
        "redo",
        "Redo; of ROIs while a tool is active",
        &[(SHIFT, Key::Z), (COMMAND, Key::Y)],
    ),
    (
        "undo",
        "Undo; of ROIs while a tool is active",
        &[(COMMAND, Key::Z)],
    ),
    (
        "propagate",
        "Propagate: the view changes in the other images, too",
        &[(COMMAND, Key::G)],
    ),
    ("sync", "Series scroll together, or not", &[]),
    (
        "sync.position",
        "Series scroll together by position in the patient",
        &[],
    ),
    ("sync.number", "Series scroll together by image number", &[]),
    ("sync.ratio", "Series scroll together by ratio", &[]),
    (
        "sync.relative",
        "Series scroll together from the images shown now",
        &[],
    ),
    (
        "zoom.pointer",
        "Zoom about the pointer, or about the middle",
        &[],
    ),
    ("enlarge", "One tile alone, or all again", &[]),
    ("layout.1", "One tile", &[]),
    ("layout.2", "Two tiles side by side", &[]),
    ("layout.4", "Two by two tiles", &[]),
    ("fullscreen", "Full screen", &[(NONE, Key::F11)]),
    ("controls", "Hide or show the controls", &[(NONE, Key::J)]),
    ("help", "The list of keys and mouse", &[(NONE, Key::F1)]),
];

const MOUSE: &[Line] = &[
    ("mouse.window", "Left button: window level and width", &[]),
    ("mouse.move", "Left button: move", &[]),
    ("mouse.zoom", "Left button: zoom", &[]),
    ("mouse.rotate", "Left button: rotate", &[]),
    ("mouse.scroll", "Left button: change the image", &[]),
];

const MPR: &[Line] = &[
    ("mpr.length", "Length", &[(NONE, Key::L)]),
    ("mpr.angle", "Angle", &[(NONE, Key::A)]),
    ("mpr.point", "Point", &[(NONE, Key::X)]),
    ("mpr.rectangle", "Rectangle", &[(NONE, Key::Q)]),
    ("mpr.oval", "Oval", &[(NONE, Key::C)]),
    ("mpr.closed_polygon", "Closed polygon", &[(NONE, Key::G)]),
    ("mpr.open_polygon", "Open polygon", &[(NONE, Key::U)]),
    ("mpr.pencil", "Pencil", &[(NONE, Key::D)]),
    ("mpr.arrow", "Arrow", &[(NONE, Key::W)]),
    ("mpr.text", "Text", &[(NONE, Key::T)]),
];

const CPR: &[Line] = &[
    ("cpr.path", "Draw the path", &[(NONE, Key::P)]),
    ("cpr.automatic", "Find the path", &[(NONE, Key::A)]),
    ("cpr.position", "Position on the path", &[(NONE, Key::S)]),
    ("cpr.measure", "Measure", &[(NONE, Key::M)]),
];

const VOLUME: &[Line] = &[
    (
        "3d.controls",
        "Hide or show the controls",
        &[(NONE, Key::J)],
    ),
    (
        "3d.play",
        "Play or stop the flight, or the phases of a series in time",
        &[(NONE, Key::Space)],
    ),
    ("3d.turn", "Mouse: turn", &[(NONE, Key::T)]),
    ("3d.window", "Mouse: window", &[(NONE, Key::W)]),
    ("3d.move", "Mouse: move", &[(NONE, Key::M)]),
    ("3d.zoom", "Mouse: zoom", &[(NONE, Key::Z)]),
    ("3d.scissor", "Mouse: scissor", &[(NONE, Key::S)]),
    ("3d.bone", "Mouse: bone removal", &[(NONE, Key::B)]),
    ("3d.length", "Length", &[(NONE, Key::L)]),
    ("3d.point", "Point", &[(NONE, Key::X)]),
    ("3d.bodies", "ROI Volumes", &[(NONE, Key::V)]),
    (
        "3d.appearance",
        "Appearance: slab, surfaces, shading, background",
        &[(NONE, Key::A)],
    ),
    ("3d.side.1", "Look from the front", &[(NONE, Key::Num1)]),
    ("3d.side.2", "Look from the back", &[(NONE, Key::Num2)]),
    ("3d.side.3", "Look from the left", &[(NONE, Key::Num3)]),
    ("3d.side.4", "Look from the right", &[(NONE, Key::Num4)]),
    ("3d.side.5", "Look from the head", &[(NONE, Key::Num5)]),
    ("3d.side.6", "Look from the feet", &[(NONE, Key::Num6)]),
    ("3d.invert", "Invert", &[(NONE, Key::I)]),
    ("3d.fit", "Fit", &[(NONE, Key::F)]),
    ("3d.reset", "Reset", &[(NONE, Key::R)]),
    ("3d.afresh", "Begin afresh", &[(SHIFT, Key::R)]),
    (
        "3d.undo",
        "Undo the last cut, or measurement",
        &[(COMMAND, Key::Z)],
    ),
    (
        "3d.redo",
        "Redo the cut, or measurement",
        &[(COMMAND, Key::Y)],
    ),
];

/// They depend on what is going on, or are the same in all programs.
const FIXED: &[(Scope, &str, Line)] = &[
    (
        Scope::List,
        "List of studies",
        (
            "list.move",
            "Another study, or a series",
            &[
                (NONE, Key::ArrowUp),
                (NONE, Key::ArrowDown),
                (NONE, Key::ArrowLeft),
                (NONE, Key::ArrowRight),
            ],
        ),
    ),
    (
        Scope::List,
        "List of studies",
        ("list.search", "Search for a patient", &[(COMMAND, Key::F)]),
    ),
    (
        Scope::List,
        "List of studies",
        ("list.all", "Select all", &[(COMMAND, Key::A)]),
    ),
    (
        Scope::List,
        "List of studies",
        ("list.open", "Open", &[(NONE, Key::Enter)]),
    ),
    (
        Scope::List,
        "List of studies",
        ("list.comment", "Write the comment", &[(NONE, Key::F2)]),
    ),
    (
        Scope::List,
        "List of studies",
        (
            "list.results",
            "Retrieve the selected results of a search",
            &[(NONE, Key::Space)],
        ),
    ),
    (
        Scope::Viewer,
        "View",
        (
            "back",
            "End the ROI tool; back to all tiles, or from the full screen",
            &[(NONE, Key::Escape)],
        ),
    ),
    (
        Scope::Volume3d,
        "3D",
        (
            "3d.cut",
            "Scissor: hide outside the outline, hide inside, show inside",
            &[(NONE, Key::Enter), (NONE, Key::Delete), (NONE, Key::Tab)],
        ),
    ),
    (
        Scope::Volume3d,
        "3D",
        (
            "3d.arrows",
            "Turn, or fly inside of a vessel",
            &[
                (NONE, Key::ArrowUp),
                (NONE, Key::ArrowDown),
                (NONE, Key::ArrowLeft),
                (NONE, Key::ArrowRight),
                (NONE, Key::PageUp),
                (NONE, Key::PageDown),
            ],
        ),
    ),
];

fn chords(keys: &[(Modifiers, Key)]) -> Vec<Chord> {
    keys.iter().map(|(m, k)| Chord::new(*m, *k)).collect()
}

fn all() -> Vec<Action> {
    let mut all = Vec::new();
    let add = &mut |scope, group, lines: &[Line], fixed| {
        for (id, name, keys) in lines {
            all.push(Action {
                id,
                name,
                group,
                scope,
                usual: chords(keys),
                fixed,
            });
        }
    };
    let program = "Everywhere";
    add(Scope::Everywhere, program, EVERYWHERE, false);
    for (id, menus, name) in FUNCTIONS {
        let group = match menus {
            ["2D Viewer"] => "Images",
            ["3D Viewer"] => "3D Viewer",
            ["ROI", ..] => "ROIs",
            _ => program,
        };
        add(Scope::Everywhere, group, &[(id, name, &[])], false);
    }
    add(Scope::Viewer, "Images", IMAGES, false);
    add(Scope::Viewer, "View", VIEW, false);
    let digits: [Key; 9] = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
    ];
    const NAMES: [&str; 9] = [
        "First window of the menu",
        "Second window of the menu",
        "Third window of the menu",
        "Fourth window of the menu",
        "Fifth window of the menu",
        "Sixth window of the menu",
        "Seventh window of the menu",
        "Eighth window of the menu",
        "Ninth window of the menu",
    ];
    for ((id, name), key) in PRESETS.into_iter().zip(NAMES).zip(digits) {
        add(
            Scope::Viewer,
            "Window",
            &[(id, name, &[(NONE, key)])],
            false,
        );
    }
    let window: &[Line] = &[
        ("window.file", "Window as in the file", &[(NONE, Key::Num0)]),
        ("window.full", "Full dynamic", &[]),
    ];
    add(Scope::Viewer, "Window", window, false);
    add(Scope::Viewer, "Mouse", MOUSE, false);
    add(Scope::Mpr, "MPR", MPR, false);
    add(Scope::Cpr, "Curved MPR", CPR, false);
    for (mpr, cpr, name, keys) in PLANES {
        add(Scope::Mpr, "MPR", &[(mpr, name, keys)], false);
        add(Scope::Cpr, "Curved MPR", &[(cpr, name, keys)], false);
    }
    add(Scope::Volume3d, "3D", VOLUME, false);
    for (scope, group, line) in FIXED {
        add(*scope, group, &[*line], true);
    }
    for (tool, name, key) in TOOLS {
        let line = (tool_id(tool), name, &[key][..]);
        add(Scope::Viewer, "ROIs", &[line], false);
    }
    all
}

const PLAIN_SHIFT: Modifiers = Modifiers::SHIFT;

/// The viewer with the keys that Horos has when it is new. What has lost its key to one of them
/// has the same one with Shift, and the rest keeps the usual keys. Tab, for the next kind of
/// text, goes through the controls on Windows.
pub const AS_IN_HOROS: &[(&str, (Modifiers, Key))] = &[
    ("window.file", (NONE, Key::Backtick)),
    ("window.full", (NONE, Key::Num0)),
    ("mouse.window", (NONE, Key::W)),
    ("mouse.move", (NONE, Key::M)),
    ("mouse.zoom", (NONE, Key::Z)),
    ("mouse.rotate", (NONE, Key::I)),
    ("roi.oval", (NONE, Key::E)),
    ("roi.arrow", (NONE, Key::Q)),
    ("roi.open_polygon", (NONE, Key::O)),
    ("roi.closed_polygon", (NONE, Key::C)),
    ("roi.point", (NONE, Key::P)),
    ("roi.repulsor", (NONE, Key::R)),
    ("roi.select", (NONE, Key::S)),
    ("status.none", (NONE, Key::Comma)),
    ("status.unread", (NONE, Key::Period)),
    ("status.reviewed", (NONE, Key::Slash)),
    ("status.dictated", (NONE, Key::Backslash)),
    ("magnifier", (PLAIN_SHIFT, Key::Z)),
    ("invert", (PLAIN_SHIFT, Key::I)),
    ("roi.eraser", (PLAIN_SHIFT, Key::E)),
    ("roi.rectangle", (PLAIN_SHIFT, Key::Q)),
    ("overlays", (PLAIN_SHIFT, Key::O)),
    ("key_image.before", (PLAIN_SHIFT, Key::P)),
    ("reset", (PLAIN_SHIFT, Key::R)),
    ("smooth", (PLAIN_SHIFT, Key::S)),
];

/// The groups in the order of the list.
pub const GROUPS: [&str; 11] = [
    "Everywhere",
    "List of studies",
    "Images",
    "View",
    "Window",
    "Mouse",
    "ROIs",
    "3D Viewer",
    "MPR",
    "Curved MPR",
    "3D",
];

pub fn actions() -> &'static [Action] {
    static ALL: LazyLock<Vec<Action>> = LazyLock::new(all);
    &ALL
}

/// By [`Action::id`].
pub fn action(id: &str) -> Option<&'static Action> {
    actions().iter().find(|a| a.id == id)
}

/// The tool for ROIs that a function chooses.
pub fn roi_tool(id: &str) -> Option<Tool> {
    TOOLS.iter().map(|t| t.0).find(|t| tool_id(*t) == id)
}
