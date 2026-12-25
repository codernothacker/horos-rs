//! `web.sqlite`: settings, accounts and the access log. Its folder is closed to other users.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, params};
use viewer_library::{AlbumId, StudyId, UnixTime};

use crate::error::{Error, Result};
use crate::model::*;
use crate::password::Stored;

pub(crate) const FILE_NAME: &str = "web.sqlite";
const VERSION: i64 = 1;
const SCHEMA: &str = "
CREATE TABLE setting (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE account (
    -- Never used again, as the log and sessions mean this one.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    -- For comparing.
    fold TEXT NOT NULL UNIQUE,
    salt BLOB NOT NULL,
    hash BLOB NOT NULL,
    memory INTEGER NOT NULL,
    passes INTEGER NOT NULL,
    -- JSON list, or NULL for everything.
    albums TEXT,
    files INTEGER NOT NULL,
    last_login INTEGER
);
CREATE TABLE access (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    time INTEGER NOT NULL,
    until INTEGER NOT NULL,
    count INTEGER NOT NULL,
    account TEXT,
    origin TEXT NOT NULL,
    action INTEGER NOT NULL,
    study INTEGER
);
CREATE INDEX access_until ON access (until);
";

/// The log is kept for so long, and not longer than so many lines.
const KEEP: i64 = 180 * 86_400;
const LINES: i64 = 50_000;
/// Equal lines within so many seconds become one.
const TOGETHER: i64 = 600;

pub(crate) struct Store(Mutex<Connection>);

pub(crate) fn now() -> UnixTime {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs() as i64)
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Accounts whose names look the same are the same.
pub(crate) fn fold(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let name = name.trim().nfkc().flat_map(char::to_lowercase);
    name.collect()
}

fn account(r: &Row) -> rusqlite::Result<(Account, Stored)> {
    let albums: Option<String> = r.get(6)?;
    // A list that cannot be read allows nothing.
    let albums = albums.map(|a| serde_json::from_str::<Vec<i64>>(&a).unwrap_or_default());
    let account = Account {
        id: AccountId(r.get(0)?),
        name: r.get(1)?,
        albums: albums.map(|a| a.into_iter().map(AlbumId).collect()),
        files: r.get(7)?,
        last_login: r.get(8)?,
    };
    let stored = Stored {
        salt: r.get(2)?,
        hash: r.get(3)?,
        memory: r.get(4)?,
        passes: r.get(5)?,
    };
    Ok((account, stored))
}

const ACCOUNT: &str =
    "SELECT id, name, salt, hash, memory, passes, albums, files, last_login FROM account";

impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        let mut db = Connection::open(root.join(FILE_NAME))?;
        db.pragma_update(None, "journal_mode", "wal")?;
        // Every image that somebody looks at is a line. The last ones may be lost with the power.
        db.pragma_update(None, "synchronous", "normal")?;
        db.pragma_update(None, "secure_delete", true)?;
        let found: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        match found {
            0 => {
                let tx = db.transaction()?;
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "user_version", VERSION)?;
                tx.commit()?;
            }
            VERSION => {}
            found => {
                return Err(Error::NewerVersion {
                    found,
                    known: VERSION,
                });
            }
        }
        Ok(Self(Mutex::new(db)))
    }

    pub fn settings(&self) -> Result<WebSettings> {
        let text: Option<String> = lock(&self.0)
            .query_row("SELECT value FROM setting WHERE name = 'main'", [], |r| {
                r.get(0)
            })
            .optional()?;
        text.map_or_else(
            || Ok(WebSettings::default()),
            |t| Ok(serde_json::from_str(&t)?),
        )
    }

    pub fn set_settings(&self, settings: &WebSettings) -> Result<()> {
        let value = serde_json::to_string(settings)?;
        lock(&self.0).execute(
            "INSERT OR REPLACE INTO setting (name, value) VALUES ('main', ?1)",
            [value],
        )?;
        Ok(())
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        let db = lock(&self.0);
        let mut all = db.prepare(&format!("{ACCOUNT} ORDER BY fold"))?;
        let rows = all.query_map([], |r| account(r).map(|a| a.0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn account(&self, id: AccountId) -> Result<Option<Account>> {
        let sql = format!("{ACCOUNT} WHERE id = ?1");
        let found = lock(&self.0).query_row(&sql, [id.0], |r| account(r).map(|a| a.0));
        Ok(found.optional()?)
    }

    pub fn secret(&self, id: AccountId) -> Result<Option<Stored>> {
        let sql = format!("{ACCOUNT} WHERE id = ?1");
        let found = lock(&self.0).query_row(&sql, [id.0], |r| account(r).map(|a| a.1));
        Ok(found.optional()?)
    }

    pub fn by_name(&self, name: &str) -> Result<Option<(Account, Stored)>> {
        let sql = format!("{ACCOUNT} WHERE fold = ?1");
        let found = lock(&self.0).query_row(&sql, [fold(name)], account);
        Ok(found.optional()?)
    }

    fn check(&self, id: Option<AccountId>, config: &AccountConfig) -> Result<Option<String>> {
        let name = config.name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.contains([':', '\0']) {
            return Err(Error::Invalid(
                "a name has 1 to 64 characters, and no colon",
            ));
        }
        if name.chars().any(char::is_control) {
            return Err(Error::Invalid("this name cannot be used"));
        }
        if let Some((other, _)) = self.by_name(name)?
            && Some(other.id) != id
        {
            return Err(Error::Invalid("another account has this name"));
        }
        let albums = config.albums.as_ref().map(|albums| {
            let ids: Vec<i64> = albums.iter().map(|a| a.0).collect();
            serde_json::to_string(&ids)
        });
        Ok(albums.transpose()?)
    }

    pub fn add_account(&self, config: &AccountConfig, password: &Stored) -> Result<AccountId> {
        let albums = self.check(None, config)?;
        let db = lock(&self.0);
        db.execute(
            "INSERT INTO account (name, fold, salt, hash, memory, passes, albums, files)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                config.name.trim(),
                fold(&config.name),
                password.salt,
                password.hash,
                password.memory,
                password.passes,
                albums,
                config.files,
            ],
        )?;
        Ok(AccountId(db.last_insert_rowid()))
    }

    pub fn update_account(&self, id: AccountId, config: &AccountConfig) -> Result<()> {
        let albums = self.check(Some(id), config)?;
        let changed = lock(&self.0).execute(
            "UPDATE account SET name = ?2, fold = ?3, albums = ?4, files = ?5 WHERE id = ?1",
            params![
                id.0,
                config.name.trim(),
                fold(&config.name),
                albums,
                config.files
            ],
        )?;
        there(changed)
    }

    pub fn set_password(&self, id: AccountId, password: &Stored) -> Result<()> {
        let changed = lock(&self.0).execute(
            "UPDATE account SET salt = ?2, hash = ?3, memory = ?4, passes = ?5 WHERE id = ?1",
            params![
                id.0,
                password.salt,
                password.hash,
                password.memory,
                password.passes
            ],
        )?;
        there(changed)
    }

    pub fn remove_account(&self, id: AccountId) -> Result<()> {
        there(lock(&self.0).execute("DELETE FROM account WHERE id = ?1", [id.0])?)
    }

    /// Writes a line, or counts up the one before. `true` for a new one.
    pub fn log(
        &self,
        account: Option<&str>,
        from: &str,
        action: Action,
        study: Option<StudyId>,
        times: u32,
    ) -> Result<bool> {
        let (now, study) = (now(), study.map(|s| s.0));
        let mut db = lock(&self.0);
        let tx = db.transaction()?;
        if action == Action::LogIn {
            tx.execute(
                "UPDATE account SET last_login = ?1 WHERE name = ?2",
                params![now, account],
            )?;
        }
        let counted = tx.execute(
            "UPDATE access SET count = count + ?7, until = ?1
             WHERE id = (SELECT max(id) FROM access WHERE until > ?1 - ?6 AND account IS ?2
                 AND origin = ?3 AND action = ?4 AND study IS ?5)",
            params![now, account, from, action.code(), study, TOGETHER, times],
        )?;
        if counted == 0 {
            tx.execute(
                "INSERT INTO access (time, until, count, account, origin, action, study)
                 VALUES (?1, ?1, ?6, ?2, ?3, ?4, ?5)",
                params![now, account, from, action.code(), study, times],
            )?;
            let last = tx.last_insert_rowid();
            tx.execute(
                "DELETE FROM access WHERE until < ?1 OR id <= ?2",
                [now - KEEP, last - LINES],
            )?;
        }
        tx.commit()?;
        Ok(counted == 0)
    }

    /// The latest first.
    pub fn access(&self, limit: u32) -> Result<Vec<Access>> {
        let db = lock(&self.0);
        let mut all = db.prepare(
            "SELECT time, until, count, account, origin, action, study FROM access
             ORDER BY until DESC, id DESC LIMIT ?1",
        )?;
        let rows = all.query_map([limit], |r| {
            Ok(Action::from_code(r.get(5)?).map(|action| {
                Ok(Access {
                    time: r.get(0)?,
                    until: r.get(1)?,
                    count: r.get(2)?,
                    account: r.get(3)?,
                    from: r.get(4)?,
                    action,
                    study: r.get::<_, Option<i64>>(6)?.map(StudyId),
                })
            }))
        })?;
        let rows = rows.filter_map(|r| r.transpose().map(|r| r.and_then(|r| r)));
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn there(changed: usize) -> Result<()> {
    match changed {
        0 => Err(Error::NotFound("account")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn nothing_is_there_at_first() {
        let (dir, store) = open();
        assert_eq!(store.settings().unwrap(), WebSettings::default());
        assert!(!WebSettings::default().enabled && !WebSettings::default().others);
        assert!(store.accounts().unwrap().is_empty());
        drop(store);
        assert!(Store::open(dir.path()).is_ok());
    }

    #[test]
    fn accounts_and_what_they_may_see() {
        let (_dir, store) = open();
        let password = Stored::new("quiet river stones").unwrap();
        let mut config = AccountConfig {
            name: " Ward 3 ".into(),
            albums: Some(vec![AlbumId(4)]),
            files: false,
        };
        let id = store.add_account(&config, &password).unwrap();
        assert!(store.add_account(&config, &password).is_err());
        let (found, stored) = store.by_name("WARD 3").unwrap().unwrap();
        assert_eq!((found.id, found.name.as_str()), (id, "Ward 3"));
        assert_eq!(found.albums, Some(vec![AlbumId(4)]));
        assert!(stored.matches("quiet river stones"));
        config.albums = None;
        store.update_account(id, &config).unwrap();
        assert_eq!(store.account(id).unwrap().unwrap().albums, None);
        // Damaged by hand: nothing is allowed rather than everything.
        lock(&store.0)
            .execute("UPDATE account SET albums = 'x'", [])
            .unwrap();
        assert_eq!(store.accounts().unwrap()[0].albums, Some(vec![]));
        for bad in ["", "  ", "a:b", "a\nb", &"n".repeat(65)] {
            config.name = bad.into();
            assert!(store.add_account(&config, &password).is_err());
        }
        store.remove_account(id).unwrap();
        assert!(store.remove_account(id).is_err());
        config.name = "x".into();
        assert!(store.add_account(&config, &password).unwrap() > id);
    }

    #[test]
    fn equal_lines_of_the_log_become_one() {
        let (_dir, store) = open();
        let study = Some(StudyId(3));
        for _ in 0..3 {
            store.log(Some("a"), "::1", Action::Open, study, 1).unwrap();
        }
        store.log(Some("b"), "::1", Action::Open, study, 1).unwrap();
        store
            .log(None, "::1", Action::LogInFailed, None, 1)
            .unwrap();
        store
            .log(None, "::1", Action::LogInFailed, None, 1)
            .unwrap();
        let log = store.access(10).unwrap();
        let short: Vec<_> = log
            .iter()
            .map(|a| (a.account.as_deref(), a.action, a.count, a.study))
            .collect();
        assert_eq!(
            short,
            [
                (None, Action::LogInFailed, 2, None),
                (Some("b"), Action::Open, 1, study),
                (Some("a"), Action::Open, 3, study),
            ]
        );
    }
}
