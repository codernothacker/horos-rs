use serde::{Deserialize, Serialize};
use viewer_roi_tools::Style;

/// Remembered between starts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// ROIs on the images.
    pub shown: bool,
    /// Their values beside them.
    pub values: bool,
    /// Radius in pixels of the image.
    pub brush: f64,
    /// Of new ROIs.
    pub color: [f32; 3],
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
            values: true,
            brush: 5.0,
            color: style.color,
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
    /// New ROIs have no name until somebody gives them one.
    pub fn style(&self) -> Style {
        let within = |v: f32, least, most, usual| {
            if v.is_finite() {
                v.clamp(least, most)
            } else {
                usual
            }
        };
        Style {
            name: String::new(),
            color: self.color.map(|c| within(c, 0.0, 1.0, 1.0)),
            opacity: within(self.opacity, 0.05, 1.0, 1.0),
            thickness: within(self.thickness, 0.5, 20.0, 2.0),
            smooth: self.smooth,
        }
    }
}
