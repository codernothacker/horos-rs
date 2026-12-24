//! Which studies are selected. They are known by id, so they stay selected wherever the list
//! moves them, also in parts of the list that are not loaded.

use std::collections::BTreeSet;
use viewer_library::StudyId;

#[derive(Default)]
pub struct Selection {
    ids: BTreeSet<StudyId>,
    /// The study that the keys start from and whose series are shown.
    focus: Option<(u32, StudyId)>,
    /// Where a range starts.
    anchor: Option<(u32, StudyId)>,
    /// Where the focus was before its study went away.
    last: u32,
}

impl Selection {
    pub fn ids(&self) -> Vec<StudyId> {
        self.ids.iter().copied().collect()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn contains(&self, study: StudyId) -> bool {
        self.ids.contains(&study)
    }

    pub fn focus(&self) -> Option<(u32, StudyId)> {
        self.focus
    }

    /// Place to go on from with the keys. `None` before anything was selected.
    pub fn place(&self) -> Option<u32> {
        match self.focus {
            Some((index, _)) => Some(index),
            None if self.last > 0 => Some(self.last),
            None => None,
        }
    }

    pub fn anchor(&self) -> u32 {
        self.anchor.or(self.focus).map_or(0, |a| a.0)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn one(&mut self, index: u32, study: StudyId) {
        self.ids = BTreeSet::from([study]);
        self.move_to(index, study);
        self.anchor = self.focus;
    }

    pub fn toggle(&mut self, index: u32, study: StudyId) {
        if !self.ids.remove(&study) {
            self.ids.insert(study);
        }
        self.move_to(index, study);
        self.anchor = self.focus;
    }

    /// Without selecting it.
    pub fn move_to(&mut self, index: u32, study: StudyId) {
        self.focus = Some((index, study));
        self.last = index;
    }

    pub fn range(&mut self, ids: impl IntoIterator<Item = StudyId>, add: bool) {
        if !add {
            self.ids.clear();
        }
        self.ids.extend(ids);
    }

    /// The list has changed. `place` tells where a study is now, or that it is gone. A study
    /// that is not in the list must not stay selected: nobody would see that the next
    /// command is for it as well.
    pub fn follow(&mut self, place: impl Fn(StudyId) -> Option<u32>) {
        self.ids.retain(|id| place(*id).is_some());
        let now = |old: Option<(u32, StudyId)>| old.and_then(|(_, id)| Some((place(id)?, id)));
        self.focus = now(self.focus);
        self.anchor = now(self.anchor);
        if let Some((index, _)) = self.focus {
            self.last = index;
        }
    }

    /// Everything that [`Self::follow`] asks for.
    pub fn all(&self) -> Vec<StudyId> {
        let marks = [self.focus, self.anchor].into_iter().flatten().map(|m| m.1);
        self.ids.iter().copied().chain(marks).collect()
    }

    /// Whether `place` knows everything that is selected.
    pub fn all_in(&self, place: impl Fn(StudyId) -> bool) -> bool {
        let marks = [self.focus, self.anchor].into_iter().flatten().map(|m| m.1);
        self.ids.iter().copied().chain(marks).all(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: StudyId = StudyId(10);
    const B: StudyId = StudyId(20);
    const C: StudyId = StudyId(30);

    #[test]
    fn single_several_and_ranges() {
        let mut s = Selection::default();
        assert_eq!((s.place(), s.anchor()), (None, 0));
        s.one(1, B);
        s.toggle(0, A);
        assert_eq!((s.ids(), s.focus()), (vec![A, B], Some((0, A))));
        s.toggle(0, A);
        assert_eq!(s.ids(), [B]);
        assert_eq!(s.focus(), Some((0, A)), "the keys go on from there");
        s.range([A, B, C], false);
        assert_eq!(s.len(), 3);
        s.one(2, C);
        s.range([A], true);
        assert_eq!((s.ids(), s.anchor()), (vec![A, C], 2));
    }

    #[test]
    fn what_leaves_the_list_is_not_selected_any_more() {
        let mut s = Selection::default();
        s.one(4, B);
        s.toggle(5, C);
        s.toggle(3, A);
        assert!(!s.all_in(|id| id != B));
        s.follow(|id| (id != A).then_some(7));
        assert_eq!((s.ids(), s.focus()), (vec![B, C], None));
        assert_eq!(s.place(), Some(3));
        s.follow(|_| None);
        assert_eq!(s.len(), 0);
    }
}
