//! Searches that the user keeps under a name.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::error::{Error, Result};
use crate::model::NodeId;
use crate::query::{StudySearch, study_keys};

/// Name in the settings.
const SAVED: &str = "saved-searches";
const MOST: usize = 200;
const LONGEST_NAME: usize = 100;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSearch {
    pub name: String,
    /// Without dates when `days` is given.
    pub search: StudySearch,
    /// Studies of so many days before the day of the search, and later ones. 0 begins today.
    pub days: Option<u32>,
    /// With `days`: the last of them, also counted back from the day of the search. Versions
    /// that do not know it search until today.
    pub until: Option<u32>,
    /// Which nodes to ask. `None` for those that are chosen then.
    pub nodes: Option<Vec<NodeId>>,
}

impl fmt::Debug for SavedSearch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedSearch")
            .field("nodes", &self.nodes)
            .finish_non_exhaustive()
    }
}

/// Two names that differ in this only would look like one.
fn is_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// By name.
pub(crate) fn all(db: &Db) -> Result<Vec<SavedSearch>> {
    db.stored(SAVED)
}

/// Replaces the one with this name.
pub(crate) fn save(db: &Db, search: &SavedSearch) -> Result<()> {
    let name = search.name.trim();
    if name.is_empty() || name.chars().count() > LONGEST_NAME || name.contains(char::is_control) {
        return Err(Error::Invalid("a search needs a name of 1 to 100 letters"));
    }
    if search.days.is_some_and(|d| d > 36_500) {
        return Err(Error::Invalid("there are too many days"));
    }
    if search.until > search.days {
        return Err(Error::Invalid("the first day is after the last one"));
    }
    study_keys(&search.search)?;
    let search = SavedSearch {
        name: name.to_owned(),
        ..search.clone()
    };
    db.change(SAVED, move |all: &mut Vec<SavedSearch>| {
        all.retain(|s| !is_name(&s.name, &search.name));
        if all.len() >= MOST {
            return Err(Error::Invalid("there are too many saved searches"));
        }
        all.push(search);
        all.sort_by_key(|s| s.name.to_lowercase());
        Ok(())
    })
}

pub(crate) fn remove(db: &Db, name: &str) -> Result<()> {
    db.change(SAVED, |all: &mut Vec<SavedSearch>| {
        let before = all.len();
        all.retain(|s| !is_name(&s.name, name));
        match all.len() == before {
            true => Err(Error::NotFound("search")),
            false => Ok(()),
        }
    })
}
