//! ROIs of later kinds in sets that an earlier program has saved in between.
//!
//! That program reads the lines of a bone axis as lengths, and writes them so. The version that
//! it followed is still there with the ROI as it was drawn.

use std::collections::{HashMap, HashSet, VecDeque};

use viewer_roi::Roi;

use crate::model::ImageRef;
use crate::read::{Fidelity, LoadedRoi, Report};
use crate::version::Lineage;

/// An ROI of a later kind.
#[derive(Clone, Debug)]
pub(crate) struct Lines {
    pub uid: String,
    pub image: ImageRef,
    /// The ROIs that an earlier program makes of it. The first one keeps the UID.
    pub seen: Vec<Roi>,
}

/// Puts ROIs back into the newest reports of a set that an earlier program has saved as lines,
/// when none of the lines was moved or deleted there. A new name or colour is kept. `reports`
/// are all that [`crate::lineages`] was made from, in the same order. Gives their number.
pub fn restore_later_kinds(reports: &mut [Report], set: &Lineage) -> usize {
    let index: HashMap<&str, usize> = (set.heads.iter().chain(&set.superseded))
        .map(|&i| (reports[i].version.sop_instance_uid.as_str(), i))
        .collect();
    let mut all = Vec::new();
    for &head in &set.heads {
        if reports[head].later || !reports[head].version.written_here {
            continue;
        }
        // The nearest ones before it that know the kinds. What is older was replaced by them.
        let (mut next, mut seen) = (VecDeque::from([head]), HashSet::from([head]));
        while let Some(i) = next.pop_front() {
            if reports[i].later {
                all.push((head, i));
                continue;
            }
            let before = reports[i].version.predecessors.iter();
            next.extend(before.filter_map(|uid| {
                let i = *index.get(uid.as_str())?;
                seen.insert(i).then_some(i)
            }));
        }
    }
    let mut restored = 0;
    for (head, from) in all {
        for lines in reports[from].lines.clone() {
            let drawn = reports[from].images.iter().flat_map(|i| &i.rois);
            let drawn = drawn
                .into_iter()
                .find(|r| r.uid.as_ref() == Some(&lines.uid));
            if let Some(drawn) = drawn.cloned() {
                restored += usize::from(put_back(&mut reports[head], &lines, drawn));
            }
        }
    }
    restored
}

fn put_back(report: &mut Report, lines: &Lines, mut drawn: LoadedRoi) -> bool {
    let image = report.images.iter_mut().find(|i| i.image == lines.image);
    let Some(rois) = image.map(|i| &mut i.rois) else {
        return false;
    };
    let mut found: Vec<usize> = Vec::new();
    for (n, line) in lines.seen.iter().enumerate() {
        let at = rois.iter().enumerate().position(|(i, r)| {
            let is_first = r.uid.as_ref() == Some(&lines.uid);
            is_first == (n == 0) && !found.contains(&i) && r.roi.shape == line.shape
        });
        match at {
            Some(at) => found.push(at),
            None => return false,
        }
    }
    let (Some(&first), Some(before)) = (found.first(), lines.seen.first()) else {
        return false;
    };
    // What was changed there, and not only unknown there.
    let (now, roi) = (rois[first].roi.clone(), &mut drawn.roi);
    macro_rules! keep {
        ($($field:ident),*) => {
            $(if now.$field != before.$field {
                roi.$field = now.$field;
            })*
        };
    }
    keep!(
        name, comments, color, opacity, thickness, locked, selectable, group
    );
    drawn.fidelity = Fidelity::Exact;
    rois[first] = drawn;
    let others: HashSet<usize> = found.into_iter().skip(1).collect();
    let mut i = 0;
    rois.retain(|_| {
        i += 1;
        !others.contains(&(i - 1))
    });
    true
}
