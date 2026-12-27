//! What a file for `--flow-part smooth` holds.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    /// The program and the computer, for the results.
    pub run: String,
    /// Of the content of the window, in points.
    pub size: [f32; 2],
    /// How often each one is done after the first time.
    pub repeats: usize,
    pub steps: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// For the names of the results: letters, digits and `-`.
    pub id: String,
    /// What has to be open.
    pub scene: Scene,
    #[serde(rename = "do")]
    pub play: Play,
    /// Opens it again, without images in memory, and begins as soon as the first one is there.
    #[serde(default)]
    pub at_once: bool,
    /// The image to begin with, from 0.
    #[serde(default)]
    pub image: usize,
    /// One frame of each time takes so many milliseconds longer, to see that the numbers show it.
    pub slow_ms: Option<u64>,
}

/// Series are named by their UIDs, as in `script.rs`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Scene {
    Tiles {
        study: String,
        /// One for each tile, row by row.
        series: Vec<String>,
        layout: [u32; 2],
        /// Another study and its series beside this one, linked with it.
        #[serde(default)]
        beside: Option<[String; 2]>,
        /// The other study has a window of its own.
        #[serde(default)]
        apart: bool,
        /// A series over the one in the first tile.
        #[serde(default)]
        over: Option<String>,
        /// The largest values of so many images.
        #[serde(default)]
        slab: Option<usize>,
        #[serde(default)]
        tool: Option<Drawing>,
    },
    /// Three planes.
    Planes {
        study: String,
        series: String,
        /// The largest values in this thickness.
        #[serde(default)]
        slab_mm: Option<f64>,
    },
    Volume {
        study: String,
        series: String,
        rendering: bool,
        /// Only bone, whatever the first look is.
        #[serde(default)]
        bone: bool,
    },
    /// Curved reformation along a path through these points of the patient, in mm.
    Curved {
        study: String,
        series: String,
        #[serde(default)]
        points: Vec<[f64; 3]>,
    },
    /// The studies. `open` shows the series of all of them.
    List { open: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Drawing {
    Line,
    Oval,
    Pencil,
    /// Moves an oval that is there, with its middle in pixel 256, 256.
    Move,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Play {
    /// Opens the scene. The first picture and the end of all work are measured.
    Open,
    /// One step of the wheel after the other.
    Wheel {
        steps: usize,
        seconds: f64,
        /// Turns back after so many.
        back: Option<usize>,
    },
    /// Through the whole series: the next step as soon as the image before was drawn.
    Through,
    Drag(Drag),
    /// At the rate of the file.
    Cine {
        seconds: f64,
    },
    /// Around the volume, with so many images at this rate.
    Fly {
        images: u32,
        rate: f64,
    },
    /// Types this, and takes it away again.
    Search {
        text: String,
        seconds: f64,
    },
    Import {
        folders: Vec<PathBuf>,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drag {
    pub steps: usize,
    pub seconds: f64,
    #[serde(default)]
    pub button: Button,
    #[serde(default)]
    pub keys: Vec<Key>,
    /// Nothing moves for so many seconds after each of so many steps, one after the other.
    #[serde(default)]
    pub rests: Option<Rests>,
    /// Where it begins.
    pub from: From,
    pub along: Along,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rests {
    pub every: usize,
    pub seconds: Vec<f64>,
}

impl Rests {
    /// All rests before this step, from 0.
    pub fn before(&self, step: usize) -> f64 {
        let rests = step / self.every.max(1);
        self.seconds.iter().cycle().take(rests).sum()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Alt,
    Shift,
    /// Ctrl on Windows, Cmd on a Mac.
    Command,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum From {
    /// Parts of the width and height of the picture.
    Part([f32; 2]),
    /// Points from the crosshair in the first plane.
    Crosshair([f32; 2]),
    /// A point of the path, from 0.
    PathPoint(usize),
    /// A pixel of the first image.
    Pixel([f64; 2]),
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Along {
    /// Points for each step, and after how many it turns back.
    Line { by: [f32; 2], back: Option<usize> },
    /// Around the middle of the picture or the crosshair, with degrees for each step.
    Circle { degrees: f32 },
    /// Around a place beside the beginning, as an outline.
    Outline { radius: f32, degrees: f32 },
}

pub fn read(file: &Path) -> Result<Script, String> {
    let failed = |e: String| format!("{}: {e}", file.display());
    let text = std::fs::read(file).map_err(|e| failed(e.to_string()))?;
    let script: Script = serde_json::from_slice(&text).map_err(|e| failed(e.to_string()))?;
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    for entry in &script.steps {
        if entry.id.is_empty() || !entry.id.chars().all(is_plain) {
            return Err(failed(format!("a step cannot be called {:?}", entry.id)));
        }
    }
    Ok(script)
}

/// Number of the input before which a movement goes the other way, for each of `steps`.
pub fn directions(steps: usize, back: Option<usize>) -> impl Iterator<Item = f32> {
    (0..steps).map(move |i| match back {
        Some(back) if (i / back.max(1)) % 2 == 1 => -1.0,
        _ => 1.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(steps: &str) -> Result<Script, String> {
        let text =
            format!(r#"{{"run": "r", "size": [800, 600], "repeats": 2, "steps": [{steps}]}}"#);
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("viewer-smooth-{}-{n}.json", std::process::id());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, text).unwrap();
        let script = read(&file);
        std::fs::remove_file(&file).unwrap();
        script
    }

    #[test]
    fn reads_all_kinds() {
        let script = script(
            r#"{"id": "a", "scene": {"tiles": {"study": "1", "series": ["1.1"], "layout": [1, 1],
                "slab": 10, "tool": "line"}}, "do": {"wheel": {"steps": 5, "seconds": 0.1}},
                "at_once": true, "slow_ms": 90},
            {"id": "b", "scene": {"planes": {"study": "1", "series": "1.1"}}, "do": {"drag": {
                "steps": 5, "seconds": 0.1, "button": "right", "keys": ["alt"],
                "from": {"crosshair": [150, 0]}, "along": {"circle": {"degrees": 3}}}}},
            {"id": "c", "scene": {"list": {"open": true}}, "do": {"search": {"text": "x", "seconds": 1}}},
            {"id": "d", "scene": {"volume": {"study": "1", "series": "1.1", "rendering": true}},
                "do": "open"}"#,
        )
        .unwrap();
        assert_eq!((script.steps.len(), script.repeats), (4, 2));
        assert!(script.steps[0].at_once && matches!(script.steps[3].play, Play::Open));
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        assert!(
            script(r#"{"id": "../a", "scene": {"list": {"open": true}}, "do": "open"}"#).is_err()
        );
        assert!(
            script(r#"{"id": "a", "scene": {"list": {"open": true}}, "do": "dance"}"#).is_err()
        );
    }

    #[test]
    fn a_movement_rests() {
        let rests = Rests {
            every: 2,
            seconds: vec![0.3, 1.0],
        };
        let all: Vec<f64> = (0..7).map(|i| rests.before(i)).collect();
        assert_eq!(all, [0.0, 0.0, 0.3, 0.3, 1.3, 1.3, 1.6]);
    }

    #[test]
    fn a_movement_turns_back() {
        let all: Vec<f32> = directions(5, Some(2)).collect();
        assert_eq!(all, [1.0, 1.0, -1.0, -1.0, 1.0]);
        assert!(directions(3, None).all(|d| d == 1.0));
    }
}
