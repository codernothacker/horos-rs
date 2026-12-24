//! How the files of a study are grouped into display series.
//!
//! The Series Instance UID of each file is kept as it is. For display, Horos
//! regroups files with the rules of `DicomFileDCMTKCategory.mm`; these are the
//! same ones with their default settings:
//!
//! 1. Localizers: single-frame images whose Image Type has the value
//!    `LOCALIZER` or `REF`, or whose series description contains `localizer`,
//!    `scout`, `survey`, `locator` or `tracker`, form one series per study.
//! 2. Files with one Series Instance UID but different Series Numbers are
//!    separate.
//! 3. Cardiac phases: `TPnn` at the start of Scan Options separates phases,
//!    except for secondary captures.
//! 4. Echoes: different Echo Times are separate.
//! 5. Every multi-frame file is a series of its own.
//! 6. Every single-frame CR, DR, DX, MG or RF image is a series of its own.
//! 7. Objects without pixels are separate from images, by SOP Class.
//!
//! Horos leaves the next rules to the viewer window. Here they are part of the
//! grouping, so that each display series can be shown as one stack:
//!
//! 8. Images with different rows or columns are separate.
//! 9. Images with different orientations (more than about 0.8 degrees, the
//!    tolerance of volume building) are separate, unless that would leave
//!    fewer than two images per part on average, as in radial series and
//!    rotating projections.
//!
//! Rules 1 to 7 depend on the file alone. Rules 8 and 9 look at all images of
//! a group and are applied again whenever images are added. The first image
//! always stays in the first part, so the id of that series does not change.

use viewer_types::{PlaneGeometry, dot};

const LOCALIZER_WORDS: [&str; 5] = ["localizer", "scout", "survey", "locator", "tracker"];
const PROJECTION: [&str; 5] = ["CR", "DR", "DX", "MG", "RF"];
const LOCALIZERS: &str = "localizers";
/// Cosine of the largest angle between images of one orientation. The same as
/// in `viewer_dicom_core::stack_slices`.
const SAME_DIRECTION: f64 = 0.9999;

/// What rules 1 to 7 look at.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Traits<'a> {
    pub series_uid: Option<&'a str>,
    pub series_number: Option<i32>,
    pub description: &'a str,
    pub modality: &'a str,
    pub sop_class_uid: &'a str,
    pub sop_instance_uid: &'a str,
    pub instance_number: Option<i32>,
    /// Backslash-separated.
    pub image_type: &'a str,
    pub scan_options: &'a str,
    pub echo_time: Option<f64>,
    /// 0 without pixels.
    pub frames: u32,
}

/// Files with equal keys go together, subject to rules 8 and 9.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    pub key: String,
    /// What sets the group apart from others of the same DICOM series.
    pub label: String,
}

impl Group {
    pub fn is_localizers(&self) -> bool {
        self.key == LOCALIZERS
    }
}

/// Rules 8 and 9 do not apply to the combined localizers.
pub(crate) fn splits_by_shape(key: &str) -> bool {
    key != LOCALIZERS
}

pub(crate) fn group(t: &Traits) -> Group {
    if is_localizer(t) {
        return Group {
            key: LOCALIZERS.into(),
            label: "Localizers".into(),
        };
    }
    let mut labels = Vec::new();
    let mut key = match t.series_uid {
        Some(uid) => format!("uid={uid}"),
        None => format!("none={}", t.description),
    };
    if let Some(number) = t.series_number {
        key += &format!("|number={number}");
    }
    if t.frames == 0 {
        key += &format!("|class={}", t.sop_class_uid);
    }
    if let Some(phase) = cardiac_phase(t.scan_options).filter(|_| t.modality != "SC") {
        key += &format!("|phase={phase}");
        labels.push(format!("Phase {phase:02}"));
    }
    if let Some(te) = t.echo_time {
        key += &format!("|te={te}");
        labels.push(format!("TE {te}"));
    }
    if t.frames > 1 || (t.frames == 1 && PROJECTION.contains(&t.modality)) {
        // Horos does the same: single projections with equal numbers join.
        match t.instance_number.filter(|_| t.frames == 1) {
            Some(n) => key += &format!("|image={n}"),
            None => key += &format!("|object={}", t.sop_instance_uid),
        }
        labels.push(match t.instance_number {
            Some(n) => format!("Image {n}"),
            None => "Single image".into(),
        });
    }
    Group {
        key,
        label: labels.join(", "),
    }
}

fn is_localizer(t: &Traits) -> bool {
    let description = t.description.to_lowercase();
    t.frames == 1
        && (t
            .image_type
            .split('\\')
            .any(|v| matches!(v.trim(), "LOCALIZER" | "REF"))
            || LOCALIZER_WORDS.iter().any(|w| description.contains(w)))
}

/// `TP` and one or two digits at the start of Scan Options.
fn cardiac_phase(scan_options: &str) -> Option<u32> {
    let rest = scan_options.strip_prefix("TP")?;
    // Horos wants four characters in all.
    if rest.len() < 2 {
        return None;
    }
    let digits = rest.bytes().take(2).take_while(u8::is_ascii_digit).count();
    rest[..digits].parse().ok()
}

/// What rules 8 and 9 and the display order look at.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    pub rows: u32,
    pub columns: u32,
    pub plane: Option<PlaneGeometry>,
}

pub(crate) fn same_orientation(a: &PlaneGeometry, b: &PlaneGeometry) -> bool {
    dot(a.row_dir, b.row_dir) >= SAME_DIRECTION && dot(a.col_dir, b.col_dir) >= SAME_DIRECTION
}

/// Rules 8 and 9: the part each image belongs to, numbered by first
/// appearance.
pub(crate) fn parts(images: &[Shape]) -> Vec<usize> {
    let split = |same: &dyn Fn(&Shape, &Shape) -> bool| {
        let mut first: Vec<Shape> = Vec::new();
        let of: Vec<usize> = images
            .iter()
            .map(|i| {
                first.iter().position(|f| same(f, i)).unwrap_or_else(|| {
                    first.push(*i);
                    first.len() - 1
                })
            })
            .collect();
        (of, first.len())
    };
    let same_size = |a: &Shape, b: &Shape| (a.rows, a.columns) == (b.rows, b.columns);
    let (sizes, size_count) = split(&same_size);
    let (full, full_count) = split(&|a, b| {
        same_size(a, b)
            && match (&a.plane, &b.plane) {
                (Some(a), Some(b)) => same_orientation(a, b),
                (None, None) => true,
                _ => false,
            }
    });
    if full_count == size_count {
        return sizes;
    }
    // Rule 9 is decided for each image size on its own.
    let mut images_of = vec![0; size_count];
    let mut parts_of = vec![0; size_count];
    let mut seen = vec![false; full_count];
    for (size, part) in sizes.iter().zip(&full) {
        images_of[*size] += 1;
        if !std::mem::replace(&mut seen[*part], true) {
            parts_of[*size] += 1;
        }
    }
    let mut numbers: Vec<(usize, Option<usize>)> = Vec::new();
    sizes
        .iter()
        .zip(&full)
        .map(|(size, part)| {
            let keep = parts_of[*size] * 2 <= images_of[*size];
            let id = (*size, keep.then_some(*part));
            numbers.iter().position(|n| *n == id).unwrap_or_else(|| {
                numbers.push(id);
                numbers.len() - 1
            })
        })
        .collect()
}

/// An image or frame to be put in display order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placed {
    pub plane: Option<PlaneGeometry>,
    /// Series number, instance number: used when positions do not decide.
    pub number: (Option<i32>, Option<i32>),
}

/// Which rule puts the images in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Order {
    Now,
    /// That of the versions before, for places that they have stored.
    Before,
}

/// Display order: by position along the slice normal when all images are
/// parallel and at different positions, from the end where the numbers begin.
/// Otherwise, as in time series and loops, by number, then position, then
/// order of arrival.
pub(crate) fn display_order(items: &[Placed], rule: Order) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    let first = items.first().and_then(|i| i.plane);
    let height = |i: usize| match (&first, &items[i].plane) {
        (Some(first), Some(p)) => dot(p.origin, first.normal()),
        _ => 0.0,
    };
    order.sort_by(|a, b| height(*a).total_cmp(&height(*b)));
    let stack = first.is_some_and(|first| {
        items
            .iter()
            .all(|i| i.plane.is_some_and(|p| same_orientation(&first, &p)))
    }) && order
        .windows(2)
        .all(|w| height(w[1]) - height(w[0]) >= 1e-3);
    if !stack {
        // Stable, and a missing number comes last.
        let key = |i: usize| {
            let (series, image) = items[i].number;
            (series.is_none(), series, image.is_none(), image)
        };
        order.sort_by_key(|i| key(*i));
    } else if rule == Order::Now {
        let numbers: Option<Vec<_>> = order
            .iter()
            .map(|i| Some((items[*i].number.0, items[*i].number.1?)))
            .collect();
        if numbers.is_some_and(|n| falls(&n)) {
            order.reverse();
        }
    }
    order
}

/// Whether numbers fall from one end to the other, by the rank correlation of all of them with
/// their places. Two interleaved halves reach a half, and random numbers nearly 0.
pub(crate) fn falls<N: Ord>(numbers: &[N]) -> bool {
    const CLEAR: f64 = -0.25;
    let n = numbers.len();
    let mut sorted: Vec<usize> = (0..n).collect();
    sorted.sort_by_key(|i| &numbers[*i]);
    let mut ranks = vec![0.0; n];
    for same in sorted.chunk_by(|a, b| numbers[*a] == numbers[*b]) {
        // Equal numbers share the middle of their ranks. The sum over all is the same.
        let before = sorted.partition_point(|i| numbers[*i] < numbers[same[0]]);
        let rank = before as f64 + (same.len() - 1) as f64 / 2.0;
        same.iter().for_each(|i| ranks[*i] = rank);
    }
    let middle = (n.max(1) - 1) as f64 / 2.0;
    let (mut both, mut places, mut spread) = (0.0, 0.0, 0.0);
    for (i, rank) in ranks.iter().enumerate() {
        let (x, y) = (i as f64 - middle, rank - middle);
        both += x * y;
        places += x * x;
        spread += y * y;
    }
    // All equal, or only one.
    spread > 0.0 && both <= CLEAR * (places * spread).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traits() -> Traits<'static> {
        Traits {
            series_uid: Some("1.2"),
            series_number: Some(3),
            modality: "MR",
            sop_instance_uid: "9.9",
            frames: 1,
            ..Traits::default()
        }
    }

    fn plane(angle: f64, z: f64) -> PlaneGeometry {
        let (s, c) = angle.to_radians().sin_cos();
        PlaneGeometry {
            origin: [0.0, 0.0, z],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, c, s],
            col_spacing: 1.0,
            row_spacing: 1.0,
        }
    }

    fn shape(angle: f64, z: f64) -> Shape {
        Shape {
            rows: 4,
            columns: 4,
            plane: Some(plane(angle, z)),
        }
    }

    #[test]
    fn echoes_phases_and_numbers_are_separate() {
        let base = group(&traits());
        assert_eq!(base.label, "");
        let te = |t| {
            group(&Traits {
                echo_time: Some(t),
                ..traits()
            })
        };
        assert_ne!(te(10.0).key, te(20.5).key);
        assert_eq!(te(20.5).label, "TE 20.5");
        let phase = |o| {
            group(&Traits {
                scan_options: o,
                ..traits()
            })
        };
        assert_ne!(phase("TP05").key, phase("TP10\\X").key);
        assert_eq!(phase("TP5X").label, "Phase 05");
        for none in ["TP5", "TPX1", "XTP5", "TPéé"] {
            assert_eq!(phase(none).key, base.key);
        }
        let other = group(&Traits {
            series_number: Some(4),
            ..traits()
        });
        assert_ne!(other.key, base.key);
    }

    #[test]
    fn localizers_projections_loops_and_reports() {
        let localizer = Traits {
            image_type: "ORIGINAL\\PRIMARY\\LOCALIZER",
            ..traits()
        };
        let scout = Traits {
            description: "3-plane SCOUT",
            series_uid: Some("7"),
            ..traits()
        };
        assert_eq!(group(&localizer), group(&scout));
        assert!(group(&scout).is_localizers());
        // A multi-frame scout stays on its own.
        assert!(!group(&Traits { frames: 5, ..scout }).is_localizers());

        let xray = |n| {
            group(&Traits {
                modality: "DX",
                instance_number: Some(n),
                ..traits()
            })
        };
        assert_ne!(xray(1).key, xray(2).key);
        let looped = |uid| {
            group(&Traits {
                frames: 30,
                sop_instance_uid: uid,
                instance_number: Some(1),
                ..traits()
            })
        };
        assert_ne!(looped("1").key, looped("2").key);
        let report = group(&Traits {
            frames: 0,
            sop_class_uid: "sr",
            ..traits()
        });
        assert_ne!(report.key, group(&traits()).key);
    }

    #[test]
    fn parts_by_size_and_orientation() {
        let mut stack: Vec<_> = (0..4).map(|z| shape(0.0, f64::from(z))).collect();
        assert_eq!(parts(&stack), [0; 4]);
        stack.push(shape(90.0, 0.0));
        assert_eq!(parts(&stack), [0, 0, 0, 0, 1]);
        stack.push(Shape {
            rows: 5,
            ..shape(0.0, 9.0)
        });
        assert_eq!(parts(&stack), [0, 0, 0, 0, 1, 2]);
        // Noise in the orientation does not split.
        assert_eq!(parts(&[shape(0.0, 0.0), shape(0.2, 1.0)]), [0, 0]);
        // Radial series and rotating projections stay together.
        let radial: Vec<_> = (0..12).map(|i| shape(f64::from(i) * 15.0, 0.0)).collect();
        assert_eq!(parts(&radial), [0; 12]);
        // A radial series with a scout of another size.
        let mut mixed = radial.clone();
        mixed.insert(
            3,
            Shape {
                rows: 9,
                columns: 9,
                plane: None,
            },
        );
        let got = parts(&mixed);
        assert_eq!((got[0], got[3], got[12]), (0, 1, 0));
        assert!(parts(&[]).is_empty());
    }

    #[test]
    fn order_by_position_or_number() {
        let at = |z: Option<f64>, n| Placed {
            plane: z.map(|z| plane(0.0, z)),
            number: (Some(1), n),
        };
        let stack = [
            at(Some(5.0), Some(1)),
            at(Some(-5.0), Some(2)),
            at(Some(0.0), Some(3)),
        ];
        assert_eq!(display_order(&stack, Order::Before), [1, 2, 0]);
        // Two time points at two positions.
        let time = [
            at(Some(1.0), Some(4)),
            at(Some(0.0), Some(3)),
            at(Some(1.0), Some(2)),
            at(Some(0.0), Some(1)),
        ];
        assert_eq!(display_order(&time, Order::Before), [3, 2, 1, 0]);
        let missing = [at(None, None), at(None, Some(10)), at(None, Some(9))];
        assert_eq!(display_order(&missing, Order::Before), [2, 1, 0]);
        // What has no order by position has none that could be turned round.
        assert_eq!(display_order(&time, Order::Now), [3, 2, 1, 0]);
        assert_eq!(display_order(&missing, Order::Now), [2, 1, 0]);
    }

    #[test]
    fn numbers_that_fall_turn_the_order_round() {
        // Numbers from the lowest position to the highest, and whether they turn it.
        let of = |numbers: &[Option<i32>]| {
            let all = numbers.iter().enumerate();
            let placed: Vec<Placed> = all
                .map(|(i, n)| Placed {
                    plane: Some(plane(0.3, i as f64 * 2.0)),
                    number: (Some(4), *n),
                })
                .collect();
            let order = display_order(&placed, Order::Now);
            // Whatever the order of import is.
            for by in [1, 3] {
                let mut other: Vec<_> = placed.iter().copied().enumerate().collect();
                other.rotate_left(by % numbers.len());
                other.reverse();
                let items: Vec<_> = other.iter().map(|o| o.1).collect();
                let again = display_order(&items, Order::Now);
                let again: Vec<_> = again.into_iter().map(|i| other[i].0).collect();
                assert_eq!(again, order);
            }
            let up: Vec<_> = (0..numbers.len()).collect();
            if order != up {
                assert!(order.iter().rev().eq(&up), "{order:?}");
            }
            order != up
        };
        let some = |n: &[i32]| n.iter().map(|n| Some(*n)).collect::<Vec<_>>();
        for falling in [
            &[5, 4, 3, 2, 1][..],
            &[2, 1],
            &[900, 40, 7, -3],
            // One that is out of its place, also at the beginning.
            &[4, 5, 3, 2, 1],
            &[1, 9, 8, 7, 6, 5, 4, 3, 2],
            // The even ones were made after the odd ones.
            &[7, 3, 6, 2, 5, 1, 4, 0],
            &[3, 3, 2, 2, 1, 1],
        ] {
            assert!(of(&some(falling)), "{falling:?}");
        }
        for kept in [
            &[1, 2, 3, 4, 5][..],
            &[2, 1, 3, 4, 5],
            &[0, 4, 1, 5, 2, 6, 3, 7],
            &[1, 1, 1],
            &[3, 1, 4, 2, 0, 5],
            &[1],
        ] {
            assert!(!of(&some(kept)), "{kept:?}");
        }
        // Without a number for each there is no telling.
        assert!(!of(&[Some(5), Some(4), None, Some(2), Some(1)]));
    }
}
