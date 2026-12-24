//! Which lines of text fit into the corners of an image.

use crate::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    /// In the order of the lines that [`fit_text`] takes.
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    pub fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopRight)
    }

    pub fn is_left(self) -> bool {
        matches!(self, Self::TopLeft | Self::BottomLeft)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FitLine {
    pub text: String,
    /// Lines with a high number are left out first. 0 is never left out; it is shortened when
    /// it is wider than the whole area.
    pub rank: u8,
    /// Width and height.
    pub size: [f64; 2],
}

/// A line that is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Fitted {
    pub corner: Corner,
    /// Place in the lines given for the corner.
    pub index: usize,
    /// Can be shorter than the one given.
    pub text: String,
    pub rect: Rect,
}

/// Places lines, given from top to bottom for each corner, so that none covers another one or
/// one of the areas in `taken`, with at least `gap` between them. `measure` is the width of a
/// text.
///
/// Lines step aside from `taken`, and those of rank 0 from each other. Only when the area is too
/// small for them all do these still meet.
pub fn fit_text(
    area: Rect,
    lines: &[Vec<FitLine>; 4],
    taken: &[Rect],
    gap: f64,
    mut measure: impl FnMut(&str) -> f64,
) -> Vec<Fitted> {
    // In the order in which they are stacked, from the edge inwards.
    let mut kept: Vec<(Corner, usize, FitLine)> = Vec::new();
    for (corner, lines) in Corner::ALL.into_iter().zip(lines) {
        let start = kept.len();
        for (i, line) in lines.iter().enumerate() {
            let mut line = line.clone();
            if line.size[0] > area.width {
                if line.rank > 0 {
                    continue;
                }
                line.text = shorten(&line.text, area.width, &mut measure);
                line.size[0] = measure(&line.text).min(area.width);
            }
            kept.push((corner, i, line));
        }
        if !corner.is_top() {
            kept[start..].reverse();
        }
    }
    loop {
        let rects = stack(area, &kept, taken, gap);
        let bad = |i: usize| {
            let r = &rects[i];
            let outside = r.y < area.y - 1e-6 || r.y + r.height > area.y + area.height + 1e-6;
            // One that has stepped aside so far that it is in the other half belongs to nothing.
            let middle = area.y + area.height / 2.0;
            let away = if kept[i].0.is_top() {
                r.y > middle
            } else {
                r.y + r.height < middle
            };
            outside
                || away
                || taken.iter().any(|t| meet(r, t, gap))
                || (0..kept.len()).any(|j| kept[j].0 != kept[i].0 && meet(r, &rects[j], gap))
        };
        let worst = (0..kept.len())
            .filter(|i| kept[*i].2.rank > 0 && bad(*i))
            .max_by_key(|i| kept[*i].2.rank);
        if let Some(i) = worst {
            kept.remove(i);
            continue;
        }
        // A line that steps aside can push others out, which are found in the next round.
        return kept
            .into_iter()
            .zip(rects)
            .map(|((corner, index, line), rect)| Fitted {
                corner,
                index,
                text: line.text,
                rect,
            })
            .collect();
    }
}

fn stack(area: Rect, lines: &[(Corner, usize, FitLine)], taken: &[Rect], gap: f64) -> Vec<Rect> {
    let mut used = [0.0; 4];
    let mut places: Vec<Rect> = Vec::with_capacity(lines.len());
    for (corner, _, line) in lines {
        let rect = {
            let used = &mut used[*corner as usize];
            let [width, height] = line.size;
            let x = if corner.is_left() {
                area.x
            } else {
                area.x + area.width - width
            };
            let at = |used: f64| Rect {
                x,
                y: if corner.is_top() {
                    area.y + used
                } else {
                    area.y + area.height - used - height
                },
                width,
                height,
            };
            let mut rect = at(*used);
            // Those in other corners that stay as well.
            let others = lines.iter().zip(&places);
            let others = others.filter(|(l, _)| l.0 != *corner && l.2.rank == 0 && line.rank == 0);
            let others = others.map(|(_, r)| *r);
            let obstacles: Vec<Rect> = taken.iter().copied().chain(others).collect();
            // Each is passed at most once, because the line only moves inwards.
            for _ in &obstacles {
                let Some(t) = obstacles.iter().find(|t| meet(&rect, t, gap)) else {
                    break;
                };
                *used = if corner.is_top() {
                    t.y + t.height - area.y
                } else {
                    area.y + area.height - t.y
                };
                rect = at(*used);
            }
            *used += height;
            rect
        };
        places.push(rect);
    }
    places
}

/// Closer than `gap` beside each other, or overlapping above each other.
fn meet(a: &Rect, b: &Rect, gap: f64) -> bool {
    const TOUCH: f64 = 1e-6;
    a.x < b.x + b.width + gap - TOUCH
        && b.x < a.x + a.width + gap - TOUCH
        && a.y < b.y + b.height - TOUCH
        && b.y < a.y + a.height - TOUCH
}

/// The longest beginning that fits together with "…".
fn shorten(text: &str, width: f64, measure: &mut impl FnMut(&str) -> f64) -> String {
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let cut = |n: usize| format!("{}…", text[..ends[n]].trim_end());
    let (mut fits, mut too_long) = (0, ends.len());
    while fits + 1 < too_long {
        let n = usize::midpoint(fits, too_long);
        if measure(&cut(n)) <= width {
            fits = n;
        } else {
            too_long = n;
        }
    }
    if ends.is_empty() {
        String::new()
    } else {
        cut(fits)
    }
}
