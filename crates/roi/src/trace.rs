use crate::{Mask, Point};

/// How far an outline may be from the middle between two pixels. The centres of pixels are at
/// least 0.35 from there, so they stay on their side of it.
const LOOSE: f64 = 0.3;
/// Longer pieces are not looked for, so that the work stays small.
const LONGEST: usize = 64;

/// The outlines of a brush, halfway between its pixels and those around it. There is one for
/// each part that is joined by the sides of pixels. A hole is reached by a line that goes in
/// and out again, so one outline is all of a part: its [`Mask`] has the same pixels again.
pub fn outlines(mask: &Mask) -> Vec<Vec<Point>> {
    let mut parts: Vec<(Vec<Point>, Vec<Vec<Point>>)> = Vec::new();
    let mut holes = Vec::new();
    for ring in rings(mask) {
        if turn(&ring) > 0.0 {
            parts.push((ring, Vec::new()));
        } else {
            holes.push(ring);
        }
    }
    let boxes: Vec<_> = parts.iter().map(|p| extent(&p.0)).collect();
    for hole in holes {
        // The smallest part around it: a part can lie in a hole of another one.
        let at = hole[0];
        let around = parts.iter().zip(&boxes).enumerate().filter(|(_, (p, b))| {
            b[0] <= at.x && at.x <= b[2] && b[1] <= at.y && at.y <= b[3] && is_inside(&p.0, at)
        });
        let size = |b: &[f64; 4]| (b[2] - b[0]) * (b[3] - b[1]);
        let smallest = around.min_by(|a, b| size(a.1.1).total_cmp(&size(b.1.1)));
        if let Some((i, _)) = smallest {
            parts[i].1.push(hole);
        }
    }
    let whole = |(ring, holes): (Vec<Point>, Vec<Vec<Point>>)| {
        with_holes(simple(&ring), holes.iter().map(|h| simple(h)).collect())
    };
    parts.into_iter().map(whole).collect()
}

/// Every border as a ring: around a part one way, around a hole the other way.
fn rings(mask: &Mask) -> Vec<Vec<Point>> {
    let (x, y, w, h) = mask.bounds();
    let (w, h) = (w as usize, h as usize);
    let data = mask.data();
    let on = |c: usize, r: usize| {
        // One empty pixel around all of it.
        (1..=w).contains(&c) && (1..=h).contains(&r) && data[(r - 1) * w + c - 1] != 0
    };
    // The sides of pixels between the centres of four of them. A ring goes from side to side,
    // and has the pixels of the brush on its right.
    // The left one is 3.
    const UP: usize = 0;
    const RIGHT: usize = 1;
    const DOWN: usize = 2;
    // Whether the ring that enters a square of four centres at this side is done.
    let mut seen = vec![0u8; (w + 1) * (h + 1)];
    let next = |c: usize, r: usize, from: usize| {
        let [a, b, d, e] = [on(c, r), on(c + 1, r), on(c + 1, r + 1), on(c, r + 1)];
        // It leaves over the side with the brush on the right, as it has entered. With two
        // opposite pixels, each is a part of its own.
        let out = |side: usize| match side {
            UP => !a && b,
            RIGHT => !b && d,
            DOWN => !d && e,
            _ => !e && a,
        };
        let ways = [(from + 3) % 4, (from + 1) % 4, (from + 2) % 4];
        // Around a single pixel first.
        ways.into_iter().find(|s| out(*s))
    };
    let mut out = Vec::new();
    for row in 0..=h {
        for col in 0..=w {
            // Into a square from above, with the brush on the right when looking down.
            if !(on(col, row) && !on(col + 1, row)) || seen[row * (w + 1) + col] & 1 != 0 {
                continue;
            }
            let (mut c, mut r, mut side) = (col, row, UP);
            let mut ring = Vec::new();
            loop {
                let mark = &mut seen[r * (w + 1) + c];
                if *mark & 1 << side != 0 {
                    break;
                }
                *mark |= 1 << side;
                let (dx, dy) = [(0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)][side];
                ring.push(Point::new(
                    f64::from(x) + c as f64 - 1.0 + dx,
                    f64::from(y) + r as f64 - 1.0 + dy,
                ));
                let Some(to) = next(c, r, side) else {
                    break;
                };
                // Over that side into the next square.
                match to {
                    UP => r -= 1,
                    RIGHT => c += 1,
                    DOWN => r += 1,
                    _ => c -= 1,
                }
                side = (to + 2) % 4;
            }
            if ring.len() > 2 {
                out.push(ring);
            }
        }
    }
    out
}

/// Twice the area, with a sign for the direction.
fn turn(ring: &[Point]) -> f64 {
    let next = ring.iter().cycle().skip(1);
    let pieces = ring.iter().zip(next);
    pieces.map(|(a, b)| a.x * b.y - b.x * a.y).sum()
}

fn extent(ring: &[Point]) -> [f64; 4] {
    let start = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    ring.iter().fold(start, |[l, t, r, b], p| {
        [l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)]
    })
}

fn is_inside(ring: &[Point], p: Point) -> bool {
    let next = ring.iter().cycle().skip(1);
    ring.iter().zip(next).fold(false, |inside, (a, b)| {
        let crosses =
            (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x;
        inside != crosses
    })
}

/// Without the points that are not needed.
fn simple(ring: &[Point]) -> Vec<Point> {
    let off = |a: Point, b: Point, p: Point| {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let long = dx * dx + dy * dy;
        let along = ((p.x - a.x) * dx + (p.y - a.y) * dy) / long;
        let along = if long > 0.0 {
            along.clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p.x - a.x - along * dx).hypot(p.y - a.y - along * dy)
    };
    let mut out = vec![ring[0]];
    let mut from = 0;
    while from < ring.len() {
        let fits = |to: &usize| {
            let end = ring[to % ring.len()];
            let between = ring[from + 1..*to].iter();
            between
                .into_iter()
                .all(|p| off(ring[from], end, *p) <= LOOSE)
        };
        let last = (from + LONGEST).min(ring.len());
        // The first point stays, so the last piece ends there.
        let to = (from + 1..=last)
            .take_while(fits)
            .last()
            .unwrap_or(from + 1);
        if to < ring.len() {
            out.push(ring[to]);
        }
        from = to;
    }
    if out.len() < 3 { ring.to_vec() } else { out }
}

/// One ring that goes to each hole and back, so that it has the area without them. The holes lie
/// in the ring and not in each other.
pub fn with_holes(mut ring: Vec<Point>, mut holes: Vec<Vec<Point>>) -> Vec<Point> {
    let rightmost = |h: &[Point]| {
        let most = h.iter().enumerate().max_by(|a, b| a.1.x.total_cmp(&b.1.x));
        most.map_or(0, |m| m.0)
    };
    // From the right: what is on the right of a hole then belongs to the ring already.
    holes.sort_by(|a, b| b[rightmost(b)].x.total_cmp(&a[rightmost(a)].x));
    let way = turn(&ring);
    for mut hole in holes {
        // The other way round than the ring, or its area would be added.
        if turn(&hole) * way > 0.0 {
            hole.reverse();
        }
        let start = rightmost(&hole);
        let from = hole[start];
        let next = ring.iter().cycle().skip(1);
        let crossed = ring.iter().zip(next).enumerate().filter_map(|(i, (a, b))| {
            let crosses = (a.y > from.y) != (b.y > from.y);
            let x = (b.x - a.x) * (from.y - a.y) / (b.y - a.y) + a.x;
            (crosses && x >= from.x - 1e-6).then_some((i, x))
        });
        let Some((i, x)) = crossed.min_by(|a, b| a.1.total_cmp(&b.1)) else {
            continue;
        };
        let door = Point::new(x, from.y);
        let around = hole[start..].iter().chain(&hole[..=start]).copied();
        let way: Vec<Point> = [door].into_iter().chain(around).chain([door]).collect();
        ring.splice(i + 1..i + 1, way);
    }
    ring
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Shape, Spacing, area};

    fn mask(rows: &[&str]) -> Mask {
        let data = rows.concat().bytes().map(|b| u8::from(b == b'#')).collect();
        Mask::new(3, -1, rows[0].len() as u32, rows.len() as u32, data).unwrap()
    }

    fn pixels(mask: &Mask) -> Vec<(i32, i32)> {
        let (x, y, w, _) = mask.bounds();
        let on = mask.data().iter().enumerate().filter(|p| *p.1 != 0);
        let at = on.map(|(i, _)| (x + i as i32 % w as i32, y + i as i32 / w as i32));
        at.collect()
    }

    /// Those whose centre is inside of an odd number of outlines, looked at one by one.
    fn inside(outlines: &[Vec<Point>], mask: &Mask) -> Vec<(i32, i32)> {
        let (x, y, w, h) = mask.bounds();
        let mut out = Vec::new();
        for r in y - 2..y + h as i32 + 2 {
            for c in x - 2..x + w as i32 + 2 {
                let p = Point::new(c.into(), r.into());
                let around = |o: &&Vec<Point>| Shape::ClosedPolygon(o.to_vec()).contains(p);
                if outlines.iter().filter(around).count() % 2 == 1 {
                    out.push((c, r));
                }
            }
        }
        out
    }

    #[test]
    fn parts_and_holes() {
        for (rows, parts) in [
            (&["#"][..], 1),
            (&["....", "...."], 0),
            (&["##", "##"], 1),
            // Two pixels that touch at a corner.
            (&["#.", ".#"], 2),
            (&[".#", "#."], 2),
            // A hole, and one that is open to the outside at a corner only.
            (&["###", "#.#", "###"], 1),
            (&["##.", "#.#", "###"], 1),
            // Two holes beside and below each other, and a part in a hole.
            (&["#####", "#.#.#", "#####", "#.#.#", "#####"], 1),
            (&["#####", "#...#", "#.#.#", "#...#", "#####"], 2),
            (&["#...#", "#####", "..#..", "#####"], 1),
        ] {
            let mask = mask(rows);
            let outlines = outlines(&mask);
            assert_eq!(outlines.len(), parts, "{rows:?}");
            assert_eq!(inside(&outlines, &mask), pixels(&mask), "{rows:?}");
        }
    }

    #[test]
    fn a_disc_has_few_points_and_its_area() {
        let size = 101;
        let disc = |c: i32, r: i32| (c - 50).pow(2) + (r - 50).pow(2) <= 40 * 40;
        let hole = |c: i32, r: i32| (c - 45).pow(2) + (r - 50).pow(2) <= 15 * 15;
        let data = (0..size * size).map(|i| (i % size, i / size));
        let data = data.map(|(c, r)| u8::from(disc(c, r) && !hole(c, r)));
        let mask = Mask::new(0, 0, size as u32, size as u32, data.collect()).unwrap();
        let outlines = outlines(&mask);
        assert_eq!(outlines.len(), 1);
        assert!(outlines[0].len() < 200, "{}", outlines[0].len());
        assert_eq!(inside(&outlines, &mask), pixels(&mask));
        let ring = area(&Shape::ClosedPolygon(outlines[0].clone()), Spacing::PIXELS).unwrap();
        let exact = std::f64::consts::PI * f64::from(40 * 40 - 15 * 15);
        assert!((ring / exact - 1.0).abs() < 0.01, "{ring} {exact}");
    }

    #[test]
    fn random_brushes_keep_their_pixels() {
        let mut state = 1u64;
        let mut random = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as u32
        };
        for _ in 0..3000 {
            let (w, h) = (1 + random() % 14, 1 + random() % 14);
            let most = 1 + random() % 9;
            let data = (0..w * h).map(|_| u8::from(random() % 10 < most)).collect();
            let mask = Mask::new(-4, 7, w, h, data).unwrap();
            let outlines = outlines(&mask);
            assert_eq!(inside(&outlines, &mask), pixels(&mask), "{mask:?}");
            for outline in outlines {
                let shape = Shape::ClosedPolygon(outline);
                assert!(area(&shape, Spacing::PIXELS).unwrap() > 0.4);
            }
        }
    }
}
