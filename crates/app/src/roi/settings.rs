use serde::{Deserialize, Serialize};
use viewer_roi_tools::Style;

/// The usual size of the letters beside ROIs.
pub const LETTERS: f32 = 13.0;

/// What new ROIs are called.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Names {
    /// Not at all, until somebody gives them a name.
    #[default]
    None,
    /// After their kind, with a number: "Oval 1".
    Numbered,
    /// All the same.
    Own,
}

/// `colorRotationTable` of Horos, from its green on. Without its dark blue and dark violet, which
/// can hardly be seen on black.
const IN_TURN: [[u8; 3]; 8] = [
    [0, 255, 0],
    [249, 190, 0],
    [234, 110, 53],
    [127, 255, 127],
    [255, 255, 127],
    [255, 127, 127],
    [127, 191, 255],
    [191, 127, 255],
];

/// For a new ROI, when there are this many already.
pub fn color_in_turn(there: usize) -> [f32; 3] {
    IN_TURN[there % IN_TURN.len()].map(|v| f32::from(v) / 255.0)
}

/// Remembered between starts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// ROIs on the images.
    pub shown: bool,
    /// The contours of RT Structure Sets.
    pub contours: bool,
    /// Their values beside them.
    pub values: bool,
    /// Only beside those that are selected or under the pointer.
    pub only_selected: bool,
    /// Size of the letters beside them, in points of the screen.
    pub letters: f32,
    pub names: Names,
    /// For [`Names::Own`].
    pub name: String,
    /// Radius in pixels of the image.
    pub brush: f64,
    /// Of new ROIs.
    pub color: [f32; 3],
    /// Each new ROI has another colour. A choice of a colour that was saved before stays.
    #[serde(default)]
    pub color_in_turn: bool,
    pub opacity: f32,
    pub thickness: f32,
    pub smooth: bool,
    /// The list of all ROIs beside the images.
    pub list: bool,
    /// To shrink and widen brushes.
    pub radius: f64,
    pub radius_in_mm: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let style = Style::default();
        Self {
            shown: true,
            contours: true,
            values: true,
            only_selected: false,
            letters: LETTERS,
            names: Names::default(),
            name: String::new(),
            brush: 5.0,
            color: style.color,
            color_in_turn: true,
            opacity: style.opacity,
            thickness: style.thickness,
            smooth: style.smooth,
            list: false,
            radius: 2.0,
            radius_in_mm: false,
        }
    }
}

impl Settings {
    pub fn letters(&self) -> f32 {
        if self.letters.is_finite() {
            self.letters.clamp(8.0, 32.0)
        } else {
            LETTERS
        }
    }

    pub fn style(&self) -> Style {
        let within = |v: f32, least, most, usual| {
            if v.is_finite() {
                v.clamp(least, most)
            } else {
                usual
            }
        };
        Style {
            name: match self.names {
                Names::Own => self.name.clone(),
                Names::None | Names::Numbered => String::new(),
            },
            numbered: self.names == Names::Numbered,
            color: self.color.map(|c| within(c, 0.0, 1.0, 1.0)),
            opacity: within(self.opacity, 0.05, 1.0, 1.0),
            thickness: within(self.thickness, 0.5, 20.0, 2.0),
            smooth: self.smooth,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_that_was_saved_stays() {
        assert!(Settings::default().color_in_turn);
        let before = r#"{"color": [1.0, 0.0, 0.0]}"#;
        let read: Settings = serde_json::from_str(before).unwrap();
        assert!(!read.color_in_turn);
        assert_eq!(read.style().color, [1.0, 0.0, 0.0]);
        // The first one is as it always was, and nine are not all different.
        assert_eq!(color_in_turn(0), Style::default().color);
        assert_ne!(color_in_turn(1), color_in_turn(0));
        assert_eq!(color_in_turn(8), color_in_turn(0));
    }
}
