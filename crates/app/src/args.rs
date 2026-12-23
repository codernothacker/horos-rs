use std::path::PathBuf;
use viewer_render::wgpu::Backends;

pub const HELP: &str = "\
viewer-app: prototype viewer showing synthetic images only

  --gpu-info         list adapters, check their rendering against the CPU, and exit
  --backend NAME     auto (default), dx12, vulkan, metal or gl
  --software         use a software adapter (WARP on Windows, lavapipe on Linux)
  --volume N         synthetic volume is N x N x N/2 voxels (default 512, 16 to 1024)
  --no-vsync         present without waiting for the display
  --immediate        draw torn-off windows together with the main one, instead of on their
                     own; compare on Windows, where egui issue 8466 affects the latter
  --bench N          animate N frames in every window, print timings and exit
  --capture DIR      save each window's own rendering as PNG in DIR and exit

In a viewport: drag to window/level, wheel to scroll slices, Ctrl or Cmd + wheel to zoom,
right-drag to pan, double-click to reset. Drag a tab out of the dock, or use its button, to
move it to its own window; close that window to dock it again.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Help,
    GpuInfo,
    Window,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub mode: Mode,
    pub backends: Backends,
    pub software: bool,
    pub volume: u32,
    pub vsync: bool,
    pub immediate: bool,
    pub bench: Option<u32>,
    pub capture: Option<PathBuf>,
}

pub fn parse(mut input: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut args = Args {
        mode: Mode::Window,
        backends: Backends::PRIMARY | Backends::GL,
        software: false,
        volume: 512,
        vsync: true,
        immediate: false,
        bench: None,
        capture: None,
    };
    while let Some(arg) = input.next() {
        let mut value = || input.next().ok_or_else(|| format!("{arg} needs a value"));
        let number = |s: String| s.parse::<u32>().map_err(|e| format!("{arg} {s}: {e}"));
        match arg.as_str() {
            "--help" | "-h" => args.mode = Mode::Help,
            "--gpu-info" => args.mode = Mode::GpuInfo,
            "--software" => args.software = true,
            "--no-vsync" => args.vsync = false,
            "--immediate" => args.immediate = true,
            "--backend" => {
                args.backends = match value()?.as_str() {
                    "auto" => args.backends,
                    "dx12" => Backends::DX12,
                    "vulkan" => Backends::VULKAN,
                    "metal" => Backends::METAL,
                    "gl" => Backends::GL,
                    other => return Err(format!("unknown backend {other}")),
                }
            }
            "--volume" => {
                args.volume = number(value()?)?;
                if !(16..=1024).contains(&args.volume) {
                    return Err("--volume must be from 16 to 1024".into());
                }
            }
            "--bench" => args.bench = Some(number(value()?)?.max(1)),
            "--capture" => args.capture = Some(value()?.into()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> Result<Args, String> {
        parse(line.split_whitespace().map(String::from))
    }

    #[test]
    fn flags() {
        let a = run("--gpu-info --backend dx12 --software").unwrap();
        assert_eq!(
            (a.mode, a.backends, a.software),
            (Mode::GpuInfo, Backends::DX12, true)
        );
        assert_eq!(run("--bench 90 --volume 64").unwrap().bench, Some(90));
        for bad in [
            "--backend",
            "--backend dx9",
            "--volume 5",
            "--bench x",
            "file.dcm",
        ] {
            assert!(run(bad).is_err(), "{bad}");
        }
    }
}
