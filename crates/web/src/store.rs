//! `web.sqlite`: settings, accounts and the access log. Its folder is closed to other users.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, params};
use std::collections::HashSet;
use viewer_library::{AlbumId, ImageId, StudyId, UnixTime};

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

/// What came later. An older version does not see these tables, and works without them.
const MORE: &str = "
CREATE TABLE IF NOT EXISTS account_more (
    account INTEGER PRIMARY KEY,
    upload INTEGER NOT NULL,
    until INTEGER
);
CREATE TABLE IF NOT EXISTS shared (
    account INTEGER NOT NULL,
    study INTEGER NOT NULL,
    until INTEGER,
    PRIMARY KEY (account, study)
) WITHOUT ROWID;
-- What the study had when it was shared. The library uses no number twice.
CREATE TABLE IF NOT EXISTS shared_image (
    account INTEGER NOT NULL,
    study INTEGER NOT NULL,
    image INTEGER NOT NULL,
    PRIMARY KEY (account, study, image)
) WITHOUT ROWID;
-- Studies that began with a file of an account, by their Study Instance UIDs.
CREATE TABLE IF NOT EXISTS brought (
    uid TEXT PRIMARY KEY,
    account INTEGER NOT NULL
) WITHOUT ROWID;
";

/// Studies that can be shared with one account.
const SHARED: usize = 200;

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
        upload: r.get::<_, Option<bool>>(9)?.unwrap_or(false),
        until: r.get(10)?,
        shared: Vec::new(),
    };
    let stored = Stored {
        salt: r.get(2)?,
        hash: r.get(3)?,
        memory: r.get(4)?,
        passes: r.get(5)?,
    };
    Ok((account, stored))
}

const ACCOUNT: &str = "SELECT id, name, salt, hash, memory, passes, albums, files, last_login,
     upload, until FROM account LEFT JOIN account_more ON account_more.account = account.id";

fn with_shared(db: &Connection, mut account: Account) -> rusqlite::Result<Account> {
    let sql = "SELECT study, until, (SELECT count(*) FROM shared_image i
            WHERE i.account = s.account AND i.study = s.study)
        FROM shared s WHERE account = ?1 ORDER BY study DESC";
    let mut all = db.prepare_cached(sql)?;
    let rows = all.query_map([account.id.0], |r| {
        Ok(Share {
            study: StudyId(r.get(0)?),
            until: r.get(1)?,
            images: r.get(2)?,
        })
    })?;
    account.shared = rows.collect::<rusqlite::Result<_>>()?;
    Ok(account)
}

/// Writes down what the table of accounts has no place for.
fn set_more(tx: &Connection, id: i64, config: &AccountConfig) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO account_more (account, upload, until) VALUES (?1, ?2, ?3)",
        params![id, config.upload, config.until],
    )?;
    Ok(())
}

fn forget_images(tx: &Connection, id: AccountId, study: StudyId) -> rusqlite::Result<()> {
    let sql = "DELETE FROM shared_image WHERE account = ?1 AND study = ?2";
    tx.execute(sql, [id.0, study.0]).map(drop)
}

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
        db.execute_batch(MORE)?;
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
        let rows = rows.map(|a| with_shared(&db, a?));
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn account(&self, id: AccountId) -> Result<Option<Account>> {
        let sql = format!("{ACCOUNT} WHERE id = ?1");
        let db = lock(&self.0);
        let found = db.query_row(&sql, [id.0], |r| account(r).map(|a| a.0));
        let found = found.optional()?;
        Ok(found.map(|a| with_shared(&db, a)).transpose()?)
    }

    pub fn secret(&self, id: AccountId) -> Result<Option<Stored>> {
        let sql = format!("{ACCOUNT} WHERE id = ?1");
        let found = lock(&self.0).query_row(&sql, [id.0], |r| account(r).map(|a| a.1));
        Ok(found.optional()?)
    }

    pub fn by_name(&self, name: &str) -> Result<Option<(Account, Stored)>> {
        let sql = format!("{ACCOUNT} WHERE fold = ?1");
        let db = lock(&self.0);
        let found = db.query_row(&sql, [fold(name)], account).optional()?;
        let whole = found.map(|(a, stored)| Ok::<_, Error>((with_shared(&db, a)?, stored)));
        whole.transpose()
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
        let mut db = lock(&self.0);
        let tx = db.transaction()?;
        tx.execute(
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
        let id = tx.last_insert_rowid();
        set_more(&tx, id, config)?;
        tx.commit()?;
        Ok(AccountId(id))
    }

    pub fn update_account(&self, id: AccountId, config: &AccountConfig) -> Result<()> {
        let albums = self.check(Some(id), config)?;
        let mut db = lock(&self.0);
        let tx = db.transaction()?;
        let changed = tx.execute(
            "UPDATE account SET name = ?2, fold = ?3, albums = ?4, files = ?5 WHERE id = ?1",
            params![
                id.0,
                config.name.trim(),
                fold(&config.name),
                albums,
                config.files
            ],
        )?;
        there(changed)?;
        set_more(&tx, id.0, config)?;
        Ok(tx.commit()?)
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
        let mut db = lock(&self.0);
        let tx = db.transaction()?;
        for table in ["account_more", "shared", "shared_image"] {
            let sql = format!("DELETE FROM {table} WHERE account = ?1");
            tx.execute(&sql, [id.0])?;
        }
        there(tx.execute("DELETE FROM account WHERE id = ?1", [id.0])?)?;
        Ok(tx.commit()?)
    }

    /// These images of the studies, in place of what was shared of them before.
    pub fn share(
        &self,
        id: AccountId,
        studies: &[(StudyId, Vec<ImageId>)],
        until: Option<UnixTime>,
    ) -> Result<()> {
        let account = self.account(id)?.ok_or(Error::NotFound("account"))?;
        let has = |study| account.shared.iter().any(|s| s.study == study);
        let new = studies.iter().filter(|s| !has(s.0));
        if account.shared.len() + new.count() > SHARED {
            return Err(Error::Invalid(
                "so many studies cannot be shared one by one; an album can hold them",
            ));
        }
        let mut db = lock(&self.0);
        let tx = db.transaction()?;
        for (study, images) in studies {
            tx.execute(
                "INSERT OR REPLACE INTO shared (account, study, until) VALUES (?1, ?2, ?3)",
                params![id.0, study.0, until],
            )?;
            forget_images(&tx, id, *study)?;
            let mut add = tx.prepare_cached(
                "INSERT OR IGNORE INTO shared_image (account, study, image) VALUES (?1, ?2, ?3)",
            )?;
            for image in images {
                add.execute([id.0, study.0, image.0])?;
            }
        }
        Ok(tx.commit()?)
    }

    pub fn shared_images(&self, id: AccountId, study: StudyId) -> Result<HashSet<ImageId>> {
        let db = lock(&self.0);
        let sql = "SELECT image FROM shared_image WHERE account = ?1 AND study = ?2";
        let mut all = db.prepare_cached(sql)?;
        let rows = all.query_map([id.0, study.0], |r| r.get(0).map(ImageId))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn unshare(&self, id: AccountId, study: StudyId) -> Result<()> {
        let mut db = lock(&self.0);
        let tx = db.transaction()?;
        tx.execute(
            "DELETE FROM shared WHERE account = ?1 AND study = ?2",
            [id.0, study.0],
        )?;
        forget_images(&tx, id, study)?;
        Ok(tx.commit()?)
    }

    /// Whose file a study has begun with, if it was one of an account.
    pub fn brought(&self, uid: &str) -> Result<Option<AccountId>> {
        let sql = "SELECT account FROM brought WHERE uid = ?1";
        let found = lock(&self.0).query_row(sql, [uid], |r| r.get(0).map(AccountId));
        Ok(found.optional()?)
    }

    pub fn all_brought(&self) -> Result<Vec<String>> {
        let db = lock(&self.0);
        let mut all = db.prepare_cached("SELECT uid FROM brought")?;
        let rows = all.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_brought(&self, uid: &str, account: AccountId) -> Result<()> {
        lock(&self.0).execute(
            "INSERT OR REPLACE INTO brought (uid, account) VALUES (?1, ?2)",
            params![uid, account.0],
        )?;
        Ok(())
    }

    pub fn forget_brought(&self, uid: &str) -> Result<()> {
        lock(&self.0).execute("DELETE FROM brought WHERE uid = ?1", [uid])?;
        Ok(())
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
            ..AccountConfig::default()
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
    fn what_an_account_has_besides() {
        let (dir, store) = open();
        let password = Stored::new("quiet river stones").unwrap();
        let mut config = AccountConfig {
            name: "guest".into(),
            albums: Some(vec![]),
            ..AccountConfig::default()
        };
        let id = store.add_account(&config, &password).unwrap();
        let plain = store.account(id).unwrap().unwrap();
        assert!(!plain.upload && plain.until.is_none() && plain.shared.is_empty());
        (config.upload, config.until) = (true, Some(500));
        store.update_account(id, &config).unwrap();
        let of = |study, images: &[i64]| {
            let images = images.iter().map(|i| ImageId(*i)).collect::<Vec<_>>();
            (StudyId(study), images)
        };
        store.share(id, &[of(3, &[1]), of(9, &[4])], None).unwrap();
        store.share(id, &[of(9, &[5, 6])], Some(700)).unwrap();
        store.unshare(id, StudyId(3)).unwrap();
        let many: Vec<_> = (0..=SHARED as i64).map(|s| of(s, &[])).collect();
        assert!(store.share(id, &many, None).is_err());
        assert!(store.share(AccountId(77), &many[..1], None).is_err());
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        let (found, _) = store.by_name("guest").unwrap().unwrap();
        assert!(found.upload && !found.has_ended(499) && found.has_ended(500));
        let [share] = store.accounts().unwrap()[0].shared[..] else {
            panic!("one share");
        };
        assert_eq!((share.study, share.images), (StudyId(9), 2));
        assert!(!share.has_ended(699) && share.has_ended(700));
        let images = store.shared_images(id, StudyId(9)).unwrap();
        assert_eq!(images, HashSet::from([ImageId(5), ImageId(6)]));
        assert!(store.shared_images(id, StudyId(3)).unwrap().is_empty());
        // Nothing stays behind for whoever comes next.
        store.remove_account(id).unwrap();
        let left = "SELECT (SELECT count(*) FROM shared) + (SELECT count(*) FROM account_more)
            + (SELECT count(*) FROM shared_image)";
        let left: i64 = lock(&store.0).query_row(left, [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    /// Accounts of a version that knew nothing of this get nothing new.
    #[test]
    fn a_file_of_an_older_version() {
        let (dir, store) = open();
        let password = Stored::new("quiet river stones").unwrap();
        let config = AccountConfig {
            name: "a".into(),
            files: true,
            ..AccountConfig::default()
        };
        store.add_account(&config, &password).unwrap();
        let drop_all = "DROP TABLE account_more; DROP TABLE shared; DROP TABLE shared_image;
            DROP TABLE brought";
        lock(&store.0).execute_batch(drop_all).unwrap();
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        let found = store.accounts().unwrap().remove(0);
        assert!(found.files && !found.upload && found.until.is_none());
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
