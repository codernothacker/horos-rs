use std::collections::HashMap;

/// What identifies a report and says which one it follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    pub series_instance_uid: String,
    pub study_instance_uid: String,
    pub instance_number: Option<u32>,
    /// Content Date and Time, as digits. Sorts by time.
    pub created: String,
    /// SOP Instance UIDs of the reports this one replaces.
    pub predecessors: Vec<String>,
    /// Series of the segmentations it refers to.
    pub segmentation_series_uid: Option<String>,
    /// This program wrote it, so that its series can be continued.
    pub written_here: bool,
}

/// Versions that follow each other. Numbers are indices into what was given to
/// [`lineages`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lineage {
    /// Versions that none of the others follows, the newest first. Show the first. More
    /// than one is a conflict: two people changed the same set. Tell the user, and pass
    /// all of them to [`crate::save`] when it is settled.
    pub heads: Vec<usize>,
    /// Older versions, the newest first.
    pub superseded: Vec<usize>,
}

impl Lineage {
    pub fn newest(&self) -> usize {
        self.heads[0]
    }

    pub fn is_conflict(&self) -> bool {
        self.heads.len() > 1
    }
}

/// Sorts reports into sets. Reports that follow the same one belong together, also when
/// that one is missing. Reports without any relation, such as those of two programs, are
/// separate sets and all valid. The same report given twice counts once.
pub fn lineages(versions: &[Version]) -> Vec<Lineage> {
    // Union-find over the reports that exist or are named as predecessors.
    let mut ids = HashMap::<&str, usize>::new();
    let mut parent = Vec::<usize>::new();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut id = |uid, parent: &mut Vec<usize>| {
        *ids.entry(uid).or_insert_with(|| {
            parent.push(parent.len());
            parent.len() - 1
        })
    };
    let mut first = HashMap::new();
    let mut followed = std::collections::HashSet::new();
    for (i, v) in versions.iter().enumerate() {
        let me = id(v.sop_instance_uid.as_str(), &mut parent);
        first.entry(me).or_insert(i);
        for before in &v.predecessors {
            // A report cannot replace itself.
            if *before != v.sop_instance_uid {
                let other = id(before.as_str(), &mut parent);
                followed.insert(other);
                let (a, b) = (root(&mut parent, me), root(&mut parent, other));
                parent[a] = b;
            }
        }
    }
    let mut sets = HashMap::<usize, Lineage>::new();
    for (&me, &i) in &first {
        let set = sets.entry(root(&mut parent, me)).or_insert(Lineage {
            heads: Vec::new(),
            superseded: Vec::new(),
        });
        if followed.contains(&me) {
            set.superseded.push(i);
        } else {
            set.heads.push(i);
        }
    }
    let age = |&i: &usize| {
        let v = &versions[i];
        let key = (&v.created, v.instance_number, &v.sop_instance_uid);
        std::cmp::Reverse(key)
    };
    let mut out: Vec<Lineage> = sets.into_values().collect();
    for set in &mut out {
        set.heads.sort_by_key(age);
        set.superseded.sort_by_key(age);
        // Only damaged files follow each other in a circle.
        if set.heads.is_empty() {
            set.heads.push(set.superseded.remove(0));
        }
    }
    out.sort_by_key(|set| age(&set.newest()));
    out
}
