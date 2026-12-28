use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::Duration;
use viewer_render::wgpu::Backends;

pub const HELP: &str = "\
viewer-app: DICOM viewer. Not for diagnostic use.

  viewer-app [options] [PATH...]

  PATH               import a file or folder and open its study, or show the study list when
                     there are several. When the program is running with the same library,
                     that one does it, and the other options have no effect
  --                 what follows are paths, also when they begin with a dash
  --library DIR      folder of the study library (default: in the user's local app data)
  --import PATH      import a file or folder at the start; may be repeated.
                     With a DICOMDIR it asks what to import, except in tests
  --address LINK     what a link such as dicom-viewer://?methodName=DisplayStudy&... asks for.
                     Nothing may follow. The program asks before it shows something
                     Others on this computer can see a command line, so name the study by its
                     StudyInstanceUID rather than by a patient ID
  --backend NAME     auto (default), dx12, vulkan, metal or gl
  --software         use a software adapter (WARP on Windows, lavapipe on Linux)
  --practice CHAPTER the interactive tour, in a library of its own with made-up images. CHAPTER
                     is list, view, measure, mpr, volume, compare, keep or horos, or all to
                     choose there. The folder of --library must be empty then
  --gpu-info         list adapters, check their rendering against the CPU, and exit

Tests:
  --flow DIR         run through import, open, scroll, layouts and windows without a person,
                     save a picture of each step and flow.json in DIR, and exit
  --flow-part NAME   which steps: base (default), viewer, browser, compare, restart, roi,
                     measure, pacs, network, share, serve, mpr, combine, tools, volume3d, fly, cpr,
                     print, media, report, migrate, metadata, movie, video, home, data,
                     formats, databases, settings, persons, plugins, output, handout, arrange,
                     phases, hand or guide.
                     Each has its own data, see examples/make_test_data.
                     Or script: the steps of a file, or smooth: how smooth they are, also with
                     a file
  --flow-script FILE with --flow-part script or smooth: steps for any studies, see
                     src/flow/script.rs and src/flow/smooth/script.rs
  --flow-screens     with --flow, also save the windows as they are on the screen, with
                     their title bars, as NAME.screen.png (Windows only)
  --flow-limit SECS  give up after this time with exit code 3 (default 900)

  --bench N          draw the list and the study with the most images N times without a
                     window, print what the parts of a frame cost, and exit

  --prototype        made-up volumes instead of the viewer; these belong to it:
  --volume N         volume of N x N x N/2 voxels (default 512, 16 to 1024)
  --no-vsync         present without waiting for the display
  --immediate        draw torn-off windows together with the main one
  --bench N          here: animate N frames in every window, print timings and exit
  --capture DIR      save each window's own rendering as PNG in DIR and exit

In an image: wheel or arrow keys change the slice, drag to window/level, Ctrl or Cmd + drag to
pan, right-drag to zoom, right click for a menu, double-click for one image alone.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Help,
    GpuInfo,
    /// Not in the help: threads that need the device at the same time.
    GpuThreads {
        /// With the limit that wgpu has.
        original: bool,
    },
    Prototype,
    Viewer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlowPart {
    Base,
    Viewer,
    Video,
    Browser,
    /// Two studies side by side.
    Compare,
    Pacs,
    Mpr,
    Volume3d,
    Fly,
    /// Another series on top in the 3D window.
    Fused3d,
    /// Measuring in the 3D window.
    Space3d,
    /// The volumes of ROIs there.
    Bodies3d,
    /// A series in time there.
    Beat3d,
    /// Slab, surfaces, light and background there.
    Appearance3d,
    Hands3d,
    Cpr,
    Print,
    Media,
    Report,
    Migrate,
    Metadata,
    Movie,
    Handout,
    /// After a lost graphics device.
    Restart,
    Roi,
    /// Sizes and values of pixels that are set by hand.
    Measure,
    /// What is made of ROIs: histogram, plot, layers, and files for Horos.
    Regions,
    Contours,
    /// What is covered around the images.
    Shutter,
    /// The viewer with the mouse, the wheel and keys that are held.
    Hand,
    /// The settings for PET, and two series in one image.
    Pet,
    Documents,
    /// Growing and changing pixels in all phases of a series.
    Grow,
    /// How smooth it is, by the steps of a file.
    Smooth,
    /// The steps of a file.
    Script,
    /// Several images in one: thick slabs and fusion.
    Combine,
    Tools,
    /// The magnifying glass, and own tables, windows and places of texts.
    Images,
    /// The start screen with the patients.
    Home,
    /// Repeating searches, studies on other nodes, the web server and e-mail.
    Network,
    /// Libraries of other viewers, links and other programs.
    Share,
    Serve,
    /// What changes how studies and files are kept, and other ways into the library.
    Data,
    /// Pictures, documents and volumes that are no DICOM files.
    Formats,
    Databases,
    Settings,
    Persons,
    Plugins,
    /// Film on DICOM printers, raw data and the list as text.
    Output,
    /// Hanging protocols, workspaces and keys.
    Arrange,
    /// Series in time, and the true size on the screen.
    Phases,
    /// The interactive tour, with all its chapters.
    Guide,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub mode: Mode,
    pub library: Option<PathBuf>,
    pub import: Vec<PathBuf>,
    /// To be imported and shown.
    pub open: Vec<PathBuf>,
    /// Of a link, given by Windows. It can be from anybody.
    pub address: Option<String>,
    pub flow: Option<PathBuf>,
    pub flow_part: FlowPart,
    pub flow_script: Option<PathBuf>,
    pub flow_screens: bool,
    pub flow_limit: Duration,
    pub backends: Backends,
    pub software: bool,
    pub volume: u32,
    pub vsync: bool,
    pub immediate: bool,
    pub bench: Option<u32>,
    pub capture: Option<PathBuf>,
    /// Given by the program itself, see `restart.rs`.
    pub restarted: Vec<u64>,
    /// Not in the help: the device soon stops answering, see `restart.rs`.
    pub stuck: bool,
    /// The interactive tour: a chapter of it, or all.
    pub practice: Option<String>,
    /// Not in the help: the library whose keys and look the tour takes.
    pub like: Option<PathBuf>,
}

impl Args {
    /// Nobody is there to answer a dialog.
    pub fn unattended(&self) -> bool {
        self.flow.is_some() || self.bench.is_some()
    }
}

/// Everything else is a path.
pub fn is_option(arg: &OsStr) -> bool {
    arg.as_encoded_bytes().starts_with(b"-")
}

/// Options that are followed by a value.
pub const WITH_VALUE: [&str; 14] = [
    "--library",
    "--address",
    "--import",
    "--flow",
    "--flow-part",
    "--flow-script",
    "--flow-limit",
    "--backend",
    "--volume",
    "--bench",
    "--capture",
    "--practice",
    "--like",
    crate::restart::FLAG,
];

pub fn parse(mut input: impl Iterator<Item = OsString>) -> Result<Args, String> {
    let mut args = Args {
        mode: Mode::Viewer,
        library: None,
        import: Vec::new(),
        open: Vec::new(),
        address: None,
        flow: None,
        flow_part: FlowPart::Base,
        flow_script: None,
        flow_screens: false,
        flow_limit: Duration::from_secs(900),
        backends: Backends::PRIMARY | Backends::GL,
        software: false,
        volume: 512,
        vsync: true,
        immediate: false,
        bench: None,
        capture: None,
        restarted: Vec::new(),
        stuck: false,
        practice: None,
        like: None,
    };
    while let Some(arg) = input.next() {
        if !is_option(&arg) {
            args.open.push(arg.into());
            continue;
        }
        if arg == "--" {
            args.open.extend(input.by_ref().map(PathBuf::from));
            break;
        }
        let arg = arg.to_string_lossy().into_owned();
        // Paths stay as they are; on Windows they need not be valid Unicode.
        let mut path = || input.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--help" | "-h" => args.mode = Mode::Help,
            "--gpu-info" => args.mode = Mode::GpuInfo,
            "--gpu-threads" => args.mode = Mode::GpuThreads { original: false },
            "--gpu-threads-original" => args.mode = Mode::GpuThreads { original: true },
            "--gpu-stuck" => args.stuck = true,
            "--prototype" => args.mode = Mode::Prototype,
            "--library" => args.library = Some(path()?.into()),
            "--address" => {
                let link = viewer_control::links::only_address([path()?].into_iter().chain(input));
                args.address = Some(link.ok_or("the link is not one address")?);
                break;
            }
            "--import" => args.import.push(path()?.into()),
            "--flow" => args.flow = Some(path()?.into()),
            "--flow-script" => args.flow_script = Some(path()?.into()),
            "--flow-screens" => args.flow_screens = true,
            "--software" => args.software = true,
            "--no-vsync" => args.vsync = false,
            "--immediate" => args.immediate = true,
            crate::restart::FLAG => {
                let times = path()?.to_string_lossy().into_owned();
                let times = times.split(',').map(str::parse);
                args.restarted = times
                    .collect::<Result<_, _>>()
                    .map_err(|e| format!("{arg}: {e}"))?;
            }
            "--practice" => args.practice = Some(path()?.to_string_lossy().into_owned()),
            "--like" => args.like = Some(path()?.into()),
            "--capture" => args.capture = Some(path()?.into()),
            "--backend" | "--volume" | "--bench" | "--flow-limit" | "--flow-part" => {
                let value = path()?.to_string_lossy().into_owned();
                if arg == "--backend" {
                    args.backends = match value.as_str() {
                        "auto" => args.backends,
                        "dx12" => Backends::DX12,
                        "vulkan" => Backends::VULKAN,
                        "metal" => Backends::METAL,
                        "gl" => Backends::GL,
                        other => return Err(format!("unknown backend {other}")),
                    };
                    continue;
                }
                if arg == "--flow-part" {
                    args.flow_part = match value.as_str() {
                        "base" => FlowPart::Base,
                        "viewer" => FlowPart::Viewer,
                        "video" => FlowPart::Video,
                        "browser" => FlowPart::Browser,
                        "compare" => FlowPart::Compare,
                        "pacs" => FlowPart::Pacs,
                        "network" => FlowPart::Network,
                        "share" => FlowPart::Share,
                        "serve" => FlowPart::Serve,
                        "mpr" => FlowPart::Mpr,
                        "volume3d" => FlowPart::Volume3d,
                        "fly" => FlowPart::Fly,
                        "fused3d" => FlowPart::Fused3d,
                        "space3d" => FlowPart::Space3d,
                        "bodies3d" => FlowPart::Bodies3d,
                        "beat3d" => FlowPart::Beat3d,
                        "appearance3d" => FlowPart::Appearance3d,
                        "hands3d" => FlowPart::Hands3d,
                        "cpr" => FlowPart::Cpr,
                        "print" => FlowPart::Print,
                        "media" => FlowPart::Media,
                        "report" => FlowPart::Report,
                        "migrate" => FlowPart::Migrate,
                        "metadata" => FlowPart::Metadata,
                        "movie" => FlowPart::Movie,
                        "handout" => FlowPart::Handout,
                        "restart" => FlowPart::Restart,
                        "roi" => FlowPart::Roi,
                        "measure" => FlowPart::Measure,
                        "regions" => FlowPart::Regions,
                        "contours" => FlowPart::Contours,
                        "shutter" => FlowPart::Shutter,
                        "pet" => FlowPart::Pet,
                        "documents" => FlowPart::Documents,
                        "grow" => FlowPart::Grow,
                        "smooth" => FlowPart::Smooth,
                        "script" => FlowPart::Script,
                        "combine" => FlowPart::Combine,
                        "tools" => FlowPart::Tools,
                        "images" => FlowPart::Images,
                        "home" => FlowPart::Home,
                        "data" => FlowPart::Data,
                        "formats" => FlowPart::Formats,
                        "databases" => FlowPart::Databases,
                        "settings" => FlowPart::Settings,
                        "persons" => FlowPart::Persons,
                        "plugins" => FlowPart::Plugins,
                        "output" => FlowPart::Output,
                        "arrange" => FlowPart::Arrange,
                        "phases" => FlowPart::Phases,
                        "hand" => FlowPart::Hand,
                        "guide" => FlowPart::Guide,
                        other => return Err(format!("unknown part {other}")),
                    };
                    continue;
                }
                let number: u32 = value.parse().map_err(|e| format!("{arg} {value}: {e}"))?;
                match arg.as_str() {
                    "--bench" => args.bench = Some(number.max(1)),
                    "--flow-limit" => args.flow_limit = Duration::from_secs(number.into()),
                    _ if (16..=1024).contains(&number) => args.volume = number,
                    _ => return Err("--volume must be from 16 to 1024".into()),
                }
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    // Its steps are those of the tour, which is a program of its own.
    if args.flow.is_some() && args.flow_part == FlowPart::Guide {
        args.practice = Some(crate::guide::ALL.into());
    }
    if args.mode == Mode::Viewer && args.capture.is_some() {
        return Err("--capture needs --prototype".into());
    }
    if args.open.iter().any(|p| p.as_os_str().is_empty()) {
        return Err("the name of a file is empty".into());
    }
    if args.flow_screens && !cfg!(windows) {
        return Err("--flow-screens works on Windows only".into());
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> Result<Args, String> {
        parse(line.split_whitespace().map(OsString::from))
    }

    #[test]
    fn paths() {
        let a = run("--library l a.dcm --import b folder --software").unwrap();
        assert_eq!(a.open, [PathBuf::from("a.dcm"), PathBuf::from("folder")]);
        assert_eq!(a.import, [PathBuf::from("b")]);
        assert!(a.software);
        let a = run("a -- -b --software").unwrap();
        let paths = ["a", "-b", "--software"].map(PathBuf::from);
        assert_eq!((a.open, a.software), (paths.into(), false));
        assert!(parse([OsString::new()].into_iter()).is_err());
    }

    #[test]
    fn a_link_is_the_last() {
        let a = run("--library l --address horos://?methodName=x").unwrap();
        assert_eq!(a.address.as_deref(), Some("horos://?methodName=x"));
        assert_eq!(a.library, Some(PathBuf::from("l")));
        // As when somebody puts a quotation mark into a link.
        for more in ["--import x", "x", "--", "--address y"] {
            assert!(run(&format!("--address horos://? {more}")).is_err());
        }
        assert!(run("--address --import x").is_err());
    }

    #[test]
    fn options_with_a_value() {
        let options = HELP.split_whitespace().filter(|w| w.starts_with("--"));
        for option in options.filter(|o| *o != "--") {
            let result = run(option);
            let needs = result == Err(format!("{option} needs a value"));
            assert_eq!(needs, WITH_VALUE.contains(&option), "{option}");
        }
    }

    #[test]
    fn flags() {
        let a = run("--gpu-info --backend dx12 --software").unwrap();
        assert_eq!(
            (a.mode, a.backends, a.software),
            (Mode::GpuInfo, Backends::DX12, true)
        );
        let a = run("--prototype --bench 90 --volume 64").unwrap();
        assert_eq!((a.mode, a.bench), (Mode::Prototype, Some(90)));
        let a = run("--library l --import a --import b --flow f --flow-limit 5").unwrap();
        assert_eq!(a.mode, Mode::Viewer);
        assert_eq!(a.import, [PathBuf::from("a"), PathBuf::from("b")]);
        assert_eq!(a.flow_limit, Duration::from_secs(5));
        assert!(a.unattended());
        assert_eq!(a.flow_part, FlowPart::Base);
        let a = run("--flow f --flow-part browser").unwrap();
        assert_eq!(a.flow_part, FlowPart::Browser);
        let a = run("--flow f --flow-part volume3d").unwrap();
        assert_eq!(a.flow_part, FlowPart::Volume3d);
        let a = run("--flow f --flow-part script --flow-script s.json").unwrap();
        assert_eq!(a.flow_part, FlowPart::Script);
        assert_eq!(a.flow_script, Some(PathBuf::from("s.json")));
        let a = run("--bench 5").unwrap();
        assert_eq!((a.mode, a.bench), (Mode::Viewer, Some(5)));
        for bad in [
            "--backend",
            "--backend dx9",
            "--volume 5",
            "--flow-part all",
            "--prototype --bench x",
            "--capture d",
            "--library",
            "--file.dcm",
            "-x",
        ] {
            assert!(run(bad).is_err(), "{bad}");
        }
    }
}
