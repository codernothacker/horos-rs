//! All settings of the window: where each is kept, what it is called, and its limits. Settings
//! that need more than a line have a page of their own, and the window leads there.

use super::Page;
use crate::browser::{Comments, RowSize, View};
use crate::length::Unit;
use crate::movie::{Format, Height};
use crate::mpr::bar::Arrangement;
use crate::print::printer::SIZES;
use crate::roi::Names;
use crate::settings::Settings;
use crate::settings::file::Group;
use crate::viewer::pet::{ALONE, ON_TOP, OPACITIES};
use crate::viewer::{Level, MouseTool, SyncBy};
use crate::volume3d::Wheel;

pub struct Entry {
    pub section: Section,
    pub name: &'static str,
    /// Other words that somebody may look for, also those of Horos.
    words: &'static str,
    /// What it does, when the name does not say all.
    pub hint: &'static str,
    pub what: What,
    /// It depends on the memory of this computer.
    computer: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Program,
    List,
    Images,
    Mouse,
    Rois,
    Volumes,
    Print,
    Reports,
    Export,
    Network,
}

impl Section {
    pub const ALL: [Self; 10] = [
        Self::Program,
        Self::List,
        Self::Images,
        Self::Mouse,
        Self::Rois,
        Self::Volumes,
        Self::Print,
        Self::Reports,
        Self::Export,
        Self::Network,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Program => "Program",
            Self::List => "List of studies",
            Self::Images => "Images",
            Self::Mouse => "Mouse and films",
            Self::Rois => "ROIs",
            Self::Volumes => "MPR and 3D",
            Self::Print => "Printing",
            Self::Reports => "Reports",
            Self::Export => "Films and pictures as files",
            Self::Network => "Network and programs",
        }
    }
}

pub struct Number {
    pub get: fn(&Settings) -> f64,
    pub set: fn(&mut Settings, f64),
    pub range: [f64; 2],
    /// For each point that the mouse moves.
    pub step: f64,
    pub unit: &'static str,
}

/// One that can be missing, which means `none`.
pub struct Maybe {
    pub get: fn(&Settings) -> Option<u32>,
    pub set: fn(&mut Settings, Option<u32>),
    pub range: [u32; 2],
    /// When it is switched on.
    pub first: u32,
    pub unit: &'static str,
    pub none: &'static str,
}

pub struct Choice {
    pub names: &'static [&'static str],
    pub get: fn(&Settings) -> usize,
    pub set: fn(&mut Settings, usize),
}

pub enum What {
    Switch(fn(&mut Settings) -> &mut bool),
    Number(Number),
    Maybe(Maybe),
    Choice(Choice),
    Color(fn(&mut Settings) -> &mut [f32; 3]),
    /// Fields of DICOM files, see [`Comments`].
    Fields(fn(&mut Settings) -> &mut Vec<String>),
    Page(Page),
    /// Several settings at once.
    Set(Set),
}

pub struct Set {
    pub button: &'static str,
    pub is_so: fn(&Settings) -> bool,
    pub set: fn(&mut Settings),
}

const LEVELS: [Level; 5] = [
    Level::None,
    Level::Graphic,
    Level::Simple,
    Level::Basic,
    Level::Full,
];
const TOOLS: &[&str] = &["Window level and width", "Move", "Zoom", "Rotate", "Scroll"];
const ARRANGEMENTS: [Arrangement; 4] = [
    Arrangement::Main,
    Arrangement::Normal,
    Arrangement::Horizontal,
    Arrangement::Vertical,
];
const FILMS: [Format; 2] = [Format::Mp4, Format::Png];
const FILM_HEIGHTS: [Height; 3] = [Height::View, Height::P720, Height::P1080];
const PICTURES: [Format; 3] = [Format::Jpeg, Format::Png, Format::Tiff];
const PICTURE_HEIGHTS: [Height; 2] = [Height::View, Height::File];

fn at<T: PartialEq>(all: &[T], value: &T) -> usize {
    all.iter().position(|v| v == value).unwrap_or(0)
}

const fn entry(
    section: Section,
    name: &'static str,
    words: &'static str,
    hint: &'static str,
    what: What,
) -> Entry {
    Entry {
        section,
        name,
        words,
        hint,
        what,
        computer: false,
    }
}

/// Section, name, other words, explanation, and the field.
macro_rules! switch {
    ($section:ident, $name:literal, $words:literal, $hint:literal, $($field:ident).+) => {
        entry(Section::$section, $name, $words, $hint, What::Switch(|s| &mut s.$($field).+))
    };
}

/// With least and most, the step, the unit, and the type of the field.
macro_rules! number {
    ($section:ident, $name:literal, $words:literal, $hint:literal, $($field:ident).+: $kind:ty,
     [$from:literal, $to:literal], $step:literal, $unit:literal) => {
        entry(Section::$section, $name, $words, $hint, What::Number(Number {
            get: |s| s.$($field).+ as f64,
            set: |s, v| s.$($field).+ = v as $kind,
            range: [$from, $to],
            step: $step,
            unit: $unit,
        }))
    };
}

macro_rules! maybe {
    ($section:ident, $name:literal, $words:literal, $hint:literal, $($field:ident).+,
     [$from:literal, $to:literal], $first:literal, $unit:literal, $none:literal) => {
        entry(Section::$section, $name, $words, $hint, What::Maybe(Maybe {
            get: |s| s.$($field).+,
            set: |s, v| s.$($field).+ = v,
            range: [$from, $to],
            first: $first,
            unit: $unit,
            none: $none,
        }))
    };
}

/// With the names, and the values in the same order.
macro_rules! choice {
    ($section:ident, $name:literal, $words:literal, $hint:literal, $names:expr,
     $all:expr, $($field:ident).+) => {
        entry(Section::$section, $name, $words, $hint, What::Choice(Choice {
            names: $names,
            get: |s| at(&$all, &s.$($field).+),
            set: |s, i| s.$($field).+ = $all[i],
        }))
    };
}

/// One of the names of a list.
macro_rules! table {
    ($name:literal, $words:literal, $names:ident, $($field:ident).+) => {
        entry(Section::Images, $name, $words, "", What::Choice(Choice {
            names: $names,
            get: |s| $names.iter().position(|n| *n == s.$($field).+).unwrap_or(0),
            set: |s, i| s.$($field).+ = $names[i].into(),
        }))
    };
}

macro_rules! page {
    ($section:ident, $name:literal, $words:literal, $hint:literal, $page:ident) => {
        entry(
            Section::$section,
            $name,
            $words,
            $hint,
            What::Page(Page::$page),
        )
    };
}

const fn on_this_computer(mut entry: Entry) -> Entry {
    entry.computer = true;
    entry
}

/// In the order of the window.
#[rustfmt::skip]
pub static ENTRIES: &[Entry] = &[
    switch!(Program, "Always show the menu bar", "alt", "Otherwise the Alt key shows it.",
        program.menu_bar),
    on_this_computer(maybe!(Program, "Graphics memory for images and volumes",
        "gpu vram video card limit", "Without a limit the program chooses by the graphics card.",
        program.graphics_memory_mb, [256, 262_144], 2048, " MB", "no limit")),
    page!(Program, "Keyboard shortcuts", "hot keys hotkeys", "", Keys),
    page!(Program, "Plug-ins", "plugins", "", Plugins),
    page!(Program, "Databases", "library folder locations", "", Databases),
    choice!(List, "The list begins with", "patients table view", "",
        &["Patients", "Table of all studies"], [View::Patients, View::Table], browser.view),
    choice!(List, "Height of the lines", "database text font size small regular large rows", "",
        &RowSize::NAMES, RowSize::ALL, browser.rows),
    switch!(List, "Albums and sources beside the table", "drawer", "", browser.albums),
    switch!(List, "Other studies of the patient beside the table", "history drawer", "",
        browser.panes.show_history),
    maybe!(List, "Propose to delete studies older than", "clean up autoclean automatic",
        "In \"Clean up the library\". Nothing is deleted without a question.",
        browser.clean.older_than_days, [1, 36_500], 365, " days", "never"),
    maybe!(List, "Propose to delete studies not opened for", "clean up autoclean automatic",
        "", browser.clean.unopened_for_days, [1, 36_500], 180, " days", "never"),
    maybe!(List, "Propose to delete studies when less is free than",
        "clean up autoclean disk space automatic", "",
        browser.clean.free_gigabytes, [1, 100_000], 20, " GB", "never"),
    switch!(List, "Never propose studies with a comment", "clean up autoclean delete", "",
        browser.clean.keep_commented),
    switch!(List, "Find patient names that sound alike", "soundex search spelling phonetic",
        "Meier finds Mayer and Maier too.", browser.sounds_alike),
    switch!(List, "Hide the names in the table of studies", "patient name demonstration",
        "In the table and in the history beside it. The Patients view, menus, questions and opened \
         studies still show them.", browser.hide_names),
    entry(Section::List, "Make comments of these fields", "autofill automatic comments tags",
        "When files are imported. A comment that somebody has written stays.",
        What::Fields(|s| &mut s.browser.comments.fields)),
    switch!(List, "Comments made of fields for studies", "autofill automatic", "",
        browser.comments.studies),
    switch!(List, "Comments made of fields for series", "autofill automatic", "",
        browser.comments.series),
    entry(Section::Images, "Text on the images", "annotations corners name", "",
        What::Choice(Choice {
            names: &["None", "Graphics only", "Simple", "Basic (no name)", "Full (patient name)"],
            get: |s| at(&LEVELS, &s.viewer.level()),
            set: |s, i| s.viewer.set_level(LEVELS[i]),
        })),
    switch!(Images, "Leave out names and IDs", "anonymous demonstration teaching identity",
        "On the images on the screen. The files keep them.", viewer.hide_identity),
    choice!(Images, "Lengths on images are written in", "unit cm mm centimetre millimetre measure",
        "In 2D, MPR, curved MPR and 3D. Short ones have mm in any case. Tables, reports and DICOM \
         files keep their units.",
        &["cm", "mm"], Unit::ALL, program.length),
    switch!(Images, "Drawings that come with the images", "overlays", "", viewer.overlays),
    switch!(Images, "Use the shutters of the files", "cover collimation black surroundings",
        "What a file wants to be covered is covered. No value is changed.", viewer.shutter),
    switch!(Images, "Smooth pixels", "interpolation bilinear", "Otherwise they are squares.",
        viewer.smooth),
    switch!(Images, "Use the VOI LUT of the files", "window lookup table",
        "Otherwise the window level and width of the files.", viewer.use_voi_lut),
    entry(Section::Images, "Colours, window and opacity of PET",
        "horos osirix defaults positron nuclear inverse",
        "Inverted grey alone, the lower end of the window stays at 0, and over other images the \
         logarithmic opacity.",
        What::Set(Set {
            button: "As in Horos",
            is_so: |s| s.viewer.pet.is_as_in_horos(),
            set: |s| s.viewer.pet.set_as_in_horos(),
        })),
    switch!(Images, "PET begins with a window in SUV", "positron nuclear uptake",
        "Where the files say what is needed for it. Otherwise with the window of the file.",
        viewer.pet.in_suv),
    number!(Images, "This window begins at", "PET SUV minimum lower",
        "Also the lower end that stays while the window is dragged.",
        viewer.pet.from: f64, [0.0, 100.0], 0.05, " SUV"),
    number!(Images, "This window ends at", "PET SUV maximum upper", "",
        viewer.pet.to: f64, [0.1, 1000.0], 0.05, " SUV"),
    switch!(Images, "Dragging moves only the upper end of the window of PET",
        "window level width minimum fixed SUV", "", viewer.pet.fixed_minimum),
    table!("Colours of PET alone", "color table CLUT inverse black white", ALONE, viewer.pet.alone),
    table!("Colours of PET over other images", "color table CLUT fusion", ON_TOP,
        viewer.pet.on_top),
    table!("Opacity of PET over other images", "fusion blending transparency table", OPACITIES,
        viewer.pet.opacity),
    switch!(Images, "A PET/CT opens with the PET over the CT", "fusion automatic fuse blend",
        "Where the files say that both lie in one space.", viewer.pet.fuse),
    switch!(Images, "Lines where the active image cuts the others", "reference cross", "",
        viewer.reference_lines),
    switch!(Images, "Lines of its first and last image too", "reference", "",
        viewer.reference_ends),
    switch!(Images, "Small picture of the place in the body", "scout topogram", "", viewer.scout),
    switch!(Images, "Series of a study scroll together", "sync synchronise position", "",
        viewer.sync_position),
    choice!(Images, "Images that scroll together show", "sync synchronise number ratio relative",
        "Only the first one is about the same place in the body.",
        &["The same position in the patient", "The same image number",
          "The same ratio of the series", "As many images further as now"],
        SyncBy::ALL, viewer.sync_by),
    switch!(Images, "Series of a study have the same window", "sync synchronise propagate", "",
        viewer.sync_window),
    switch!(Images, "Series of a study have the same zoom", "sync synchronise propagate", "",
        viewer.sync_zoom),
    switch!(Images, "Compared studies scroll together", "sync comparison previous", "",
        viewer.pair_scroll),
    switch!(Images, "Compared studies have the same window", "sync comparison previous", "",
        viewer.pair_window),
    switch!(Images, "Compared studies have the same zoom", "sync comparison previous", "",
        viewer.pair_zoom),
    page!(Images, "Hanging protocols", "layout arrangement how studies open", "", Protocols),
    choice!(Mouse, "Left button", "mouse tool", "", TOOLS, MouseTool::ALL, viewer.mouse.left),
    choice!(Mouse, "Right button", "mouse tool", "", TOOLS, MouseTool::ALL, viewer.mouse.right),
    switch!(Mouse, "Wheel the other way round", "scroll direction reverse", "",
        viewer.scrolling.reversed),
    switch!(Mouse, "More images at a time when the wheel is turned fast", "acceleration scroll",
        "Otherwise one image for each notch.", viewer.scrolling.faster),
    switch!(Mouse, "First image after the last one", "wheel scroll loop", "",
        viewer.scrolling.round),
    switch!(Mouse, "Next series after the last image", "wheel scroll", "",
        viewer.scrolling.next_series),
    switch!(Mouse, "Next radiograph or mammogram after the last image", "wheel scroll series",
        "CR, DR, DX, MG, RF and OT", viewer.scrolling.next_projection),
    switch!(Mouse, "Zoom about the pointer", "wheel scroll centre center",
        "Otherwise about the middle of the image.", viewer.scrolling.at_pointer),
    number!(Mouse, "Magnifying glass enlarges", "magnifier loupe", "",
        viewer.magnifier.factor: f64, [1.5, 10.0], 0.02, " times"),
    number!(Mouse, "Size of the magnifying glass", "magnifier loupe", "",
        viewer.magnifier.size: f32, [100.0, 600.0], 1.0, " points"),
    number!(Mouse, "Speed of films when the files do not say", "cine loop rate frames per second",
        "", viewer.cine_rate: f64, [0.1, 120.0], 0.1, " per second"),
    switch!(Rois, "ROIs on the images", "show hide", "", viewer.rois.shown),
    switch!(Rois, "Values beside the ROIs", "measurements text", "", viewer.rois.values),
    switch!(Rois, "List of all ROIs beside the images", "manager", "", viewer.rois.list),
    switch!(Rois, "Values only beside the selected ROIs", "measurements text",
        "Or the one under the pointer.", viewer.rois.only_selected),
    number!(Rois, "Size of the letters beside ROIs", "font text", "",
        viewer.rois.letters: f32, [8.0, 32.0], 0.1, " points"),
    switch!(Rois, "Contours of RT Structure Sets", "rtstruct radiotherapy", "",
        viewer.rois.contours),
    choice!(Rois, "New ROIs get a name", "default label", "",
        &["No", "Their kind and a number", "The one that you have given"],
        [Names::None, Names::Numbered, Names::Own], viewer.rois.names),
    switch!(Rois, "Each new ROI has another colour", "color rotation turn",
        "Instead of the one below.", viewer.rois.color_in_turn),
    entry(Section::Rois, "Colour of new ROIs", "color", "",
        What::Color(|s| &mut s.viewer.rois.color)),
    entry(Section::Rois, "Opacity of new ROIs", "transparency", "", What::Number(Number {
        get: |s| (f64::from(s.viewer.rois.opacity) * 1000.0).round() / 10.0,
        set: |s, v| s.viewer.rois.opacity = (v / 100.0) as f32,
        range: [5.0, 100.0],
        step: 0.5,
        unit: " %",
    })),
    number!(Rois, "Thickness of new ROIs", "line width", "",
        viewer.rois.thickness: f32, [0.5, 20.0], 0.05, " points"),
    switch!(Rois, "Round corners of new ROIs", "smooth spline", "", viewer.rois.smooth),
    number!(Rois, "Radius of the brush", "size", "",
        viewer.rois.brush: f64, [0.5, 200.0], 0.1, " pixels"),
    number!(Rois, "Radius to shrink and widen brushes", "erode dilate morphology", "",
        viewer.rois.radius: f64, [0.0, 100.0], 0.05, ""),
    choice!(Rois, "Unit of this radius", "erode dilate radius morphology unit", "",
        &["Pixels", "Millimetres"], [false, true], viewer.rois.radius_in_mm),
    switch!(Volumes, "Begin with the axes of the patient", "oblique",
        "Otherwise with those of the images.", mpr.patient_axes),
    choice!(Volumes, "Arrangement of the views", "layout", "",
        &["One large, two small", "Two, and a high one beside", "One below the other",
          "Side by side"],
        ARRANGEMENTS, mpr.arrangement),
    switch!(Volumes, "Show the place of the pointer in the other views", "mouse position", "",
        mpr.mouse_position),
    switch!(Volumes, "All views have the same zoom", "sync", "", mpr.sync_zoom),
    choice!(Volumes, "Wheel over a volume in 3D", "scroll mouse rotate turn zoom",
        "With Ctrl it always zooms. Inside of a vessel it flies.",
        &["Turns it", "Zooms"], [Wheel::Turn, Wheel::Zoom], volume3d.wheel),
    on_this_computer(number!(Volumes, "Main memory for all volumes", "ram limit", "",
        mpr.memory_mb: u64, [256.0, 65_536.0], 32.0, " MB")),
    page!(Print, "Film printers", "dicom print camera ae title", "", FilmPrinters),
    entry(Section::Print, "Paper for PDF files", "size format a4 letter",
        "A printer has its own.",
        What::Choice(Choice {
            names: &["A4", "A3", "A5", "Letter", "Legal", "Tabloid"],
            get: |s| SIZES.iter().position(|p| p.0 == s.print.paper).unwrap_or(0),
            set: |s, i| s.print.paper = SIZES[i].0.into(),
        })),
    switch!(Print, "Landscape", "orientation", "", print.landscape),
    number!(Print, "Images in a column", "rows layout", "",
        print.rows: u32, [1.0, 12.0], 0.05, ""),
    number!(Print, "Images in a row", "columns layout", "",
        print.columns: u32, [1.0, 12.0], 0.05, ""),
    switch!(Print, "In true size", "scale millimetres", "", print.true_size),
    switch!(Print, "Text in the corners", "annotations", "", print.text),
    switch!(Print, "ROIs and overlays", "drawings", "", print.overlays),
    switch!(Reports, "Table with the measurements", "roi values", "", report.measurements),
    switch!(Reports, "Key images with the ROIs", "pictures", "", report.key_images),
    switch!(Reports, "Names of the ROIs on the key images", "texts", "", report.names),
    switch!(Reports, "Open the draft at once when a study has only one", "word libreoffice edit",
        "The Report button of the toolbar opens it in the program for such files.", report.direct),
    choice!(Export, "Films are saved as", "movie video mp4", "",
        &["MP4 (H.264)", "PNG images"], FILMS, movie.format),
    choice!(Export, "Size of films", "movie height rows", "",
        &["As on the screen", "720 rows", "1080 rows"], FILM_HEIGHTS, movie.height),
    switch!(Export, "Text on films", "movie annotations", "", movie.text),
    switch!(Export, "ROIs and overlays on films", "movie", "", movie.overlays),
    choice!(Export, "Pictures are saved as", "jpeg png tiff image", "",
        &["JPEG", "PNG", "TIFF"], PICTURES, images.format),
    choice!(Export, "Size of pictures", "jpeg png tiff height", "",
        &["As on the screen", "As in the file"], PICTURE_HEIGHTS, images.height),
    switch!(Export, "Text on pictures", "annotations", "", images.text),
    switch!(Export, "ROIs and overlays on pictures", "", "", images.overlays),
    choice!(Export, "Size of pictures saved as DICOM", "secondary capture roi height", "",
        &["As on the screen", "As in the file"], PICTURE_HEIGHTS, captures.height),
    switch!(Export, "Text on pictures saved as DICOM", "secondary capture annotations",
        "A viewer writes its own texts over them.", captures.text),
    switch!(Export, "Overlays on pictures saved as DICOM", "secondary capture", "",
        captures.overlays),
    page!(Network, "Nodes and listener", "pacs dicom locations ae title port tls", "", Nodes),
    page!(Network, "Rules for sending on", "autorouting routing forward automatic", "", Rules),
    page!(Network, "Automatic queries", "auto query retrieve pacs", "", Auto),
    page!(Network, "Web server", "portal browser sharing accounts password", "", Web),
    page!(Network, "Links and other programs", "url horos osirix calls token", "", Control),
    page!(Network, "Shared libraries", "bonjour find other viewers", "", Shared),
];

fn on_or_off(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}

impl Entry {
    /// None for what has a page of its own.
    pub fn group(&self) -> Option<Group> {
        match self.what {
            What::Page(_) | What::Set(_) => None,
            _ if self.computer => Some(Group::Computer),
            _ => Some(Group::Listed),
        }
    }

    /// For the user.
    pub fn value(&self, settings: &Settings) -> String {
        match &self.what {
            What::Switch(field) => on_or_off(*field(&mut settings.clone())),
            What::Number(n) => {
                let value = ((n.get)(settings) * 100.0).round() / 100.0;
                format!("{value}{}", n.unit)
            }
            What::Maybe(m) => match (m.get)(settings) {
                Some(value) => format!("{value}{}", m.unit),
                None => m.none.into(),
            },
            What::Choice(c) => c.names[(c.get)(settings)].into(),
            What::Color(field) => {
                let color = field(&mut settings.clone()).map(|v| (v * 255.0).round() as u8);
                format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2])
            }
            What::Fields(field) => {
                let fields = field(&mut settings.clone()).clone();
                let names: Vec<_> = fields.iter().map(|f| Comments::name(f)).collect();
                match names.is_empty() {
                    true => "none".into(),
                    false => names.join(" / "),
                }
            }
            What::Page(_) | What::Set(_) => String::new(),
        }
    }

    pub fn is_usual(&self, settings: &Settings, usual: &Settings) -> bool {
        self.value(settings) == self.value(usual)
    }

    pub fn reset(&self, settings: &mut Settings, usual: &Settings) {
        match &self.what {
            What::Switch(field) => *field(settings) = *field(&mut usual.clone()),
            What::Number(n) => (n.set)(settings, (n.get)(usual)),
            What::Maybe(m) => (m.set)(settings, (m.get)(usual)),
            What::Choice(c) => (c.set)(settings, (c.get)(usual)),
            What::Color(field) => *field(settings) = *field(&mut usual.clone()),
            What::Fields(field) => *field(settings) = field(&mut usual.clone()).clone(),
            What::Page(_) | What::Set(_) => {}
        }
    }

    /// Brings what a file says into the limits.
    pub fn tidy(&self, settings: &mut Settings, usual: &Settings) {
        match &self.what {
            What::Number(n) => {
                let value = (n.get)(settings);
                let good = if value.is_nan() {
                    (n.get)(usual)
                } else {
                    value.clamp(n.range[0], n.range[1])
                };
                if good != value {
                    (n.set)(settings, good);
                }
            }
            What::Maybe(m) => {
                let value = (m.get)(settings);
                (m.set)(settings, value.map(|v| v.clamp(m.range[0], m.range[1])));
            }
            What::Color(field) => {
                for part in field(settings) {
                    *part = if part.is_nan() {
                        1.0
                    } else {
                        part.clamp(0.0, 1.0)
                    };
                }
            }
            What::Fields(field) => Comments::tidy(field(settings)),
            What::Switch(_) | What::Choice(_) | What::Page(_) | What::Set(_) => {}
        }
    }

    /// Every word is somewhere in what is said about it.
    pub fn is_found(&self, search: &str) -> bool {
        let plain = |text: &str| text.to_lowercase().replace('-', "");
        let all = plain(&[self.section.name(), self.name, self.words, self.hint].join(" "));
        plain(search)
            .split_whitespace()
            .all(|word| all.contains(word))
    }

    /// Settings with each other value, or with some.
    #[cfg(test)]
    pub fn others(&self, usual: &Settings) -> Vec<Settings> {
        let with = |change: &dyn Fn(&mut Settings)| {
            let mut s = usual.clone();
            change(&mut s);
            s
        };
        match &self.what {
            What::Switch(field) => vec![with(&|s| *field(s) = !*field(s))],
            What::Number(n) => n
                .range
                .map(|v| with(&|s| (n.set)(s, v)))
                .into_iter()
                .filter(|s| (n.get)(s) != (n.get)(usual))
                .collect(),
            What::Maybe(m) => vec![with(&|s| (m.set)(s, Some(m.first)))],
            What::Choice(c) => (0..c.names.len())
                .filter(|i| *i != (c.get)(usual))
                .map(|i| with(&|s| (c.set)(s, i)))
                .collect(),
            What::Color(field) => (0..3)
                .map(|i| with(&|s| field(s)[i] = (field(s)[i] + 0.5) % 1.0))
                .collect(),
            What::Fields(field) => vec![with(&|s| field(s).push("0018,0015".into()))],
            What::Page(_) | What::Set(_) => Vec::new(),
        }
    }
}
