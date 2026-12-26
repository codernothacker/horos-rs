//! Files that an account brings, one with each request.
//!
//! Only an account that the user has allowed this gets so far. A file is checked and stored like
//! any other import, but by whom it was brought counts:
//!
//! * Nothing that is here already is replaced or changed: neither by another version of the same
//!   object, nor where the stored file is damaged or gone. The user is asked for no decision.
//! * It is not added to a study that the account may not see as a whole, as others rely on what is in it.
//! * A study that begins with it is in no album of any account by itself, see `Site::page`.
//!   Whoever brings files decides about what they say, but not about who sees them.

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dicom_dictionary_std::tags;
use http_body::Body;
use hyper::Response;
use hyper::body::Incoming;
use tokio::task::spawn_blocking;
use tokio::time::timeout;
use viewer_dicom_core::DicomFile;
use viewer_library::{Error, Received, StudyRow};

use crate::body::{Answer, SLOWEST, STALLED, json};
use crate::model::Account;
use crate::parse::{Outcome, Refusal};
use crate::password::random;
use crate::route::Asked;
use crate::site::{BUSY, FAILED, Site};
use crate::store::lock;

/// Of one file.
const MOST: u64 = if cfg!(test) { 4 << 20 } else { 2 << 30 };
/// So much stays free on the disk, far more than other imports leave: nobody can stop the
/// program with what he sends.
pub(crate) const RESERVE: u64 = 4 << 30;
/// Bytes between two looks at the disk.
const LOOK: u64 = 64 << 20;
/// Bytes that are read at once.
const PART: usize = 256 << 10;

const LARGE: Refusal = Refusal(413, "this file is too large");
const FULL: Refusal = Refusal(507, "there is no room for files on this computer");
const NO_DICOM: Refusal = Refusal(422, "this is no DICOM file that can be taken");
const OTHER: Refusal = Refusal(
    409,
    "another version of this file is here already, and stays",
);
/// Does not say why, which would tell what is in the library.
const NOT_TAKEN: Refusal = Refusal(403, "this file is not taken from this account");

const MISFIT: Refusal = Refusal(
    409,
    "its study is here already, with another patient or a later date",
);

/// The library does not look into folders with such a name for new files.
fn folder(site: &Site) -> PathBuf {
    site.library.incoming_dir().join(".upload")
}

/// Removes what a crash has left, of which nobody was told that it is stored.
pub(crate) fn tidy(site: &Site) {
    let _ = fs::remove_dir_all(folder(site));
    // A study that is gone can come back in another way.
    for uid in site.store.all_brought().unwrap_or_default() {
        let there = site.library.studies_by_study_instance_uid(&uid);
        if there.is_ok_and(|rows| rows.is_empty()) {
            let _ = site.store.forget_brought(&uid);
        }
    }
}

/// A file under a name that nobody has chosen, gone when this is dropped.
struct Part {
    path: PathBuf,
    file: Option<File>,
}

impl Part {
    fn new(site: &Site) -> io::Result<Self> {
        let folder = folder(site);
        fs::create_dir_all(&folder)?;
        let name = random::<16>().map_err(|_| io::ErrorKind::Other)?;
        let name: String = name.iter().map(|b| format!("{b:02x}")).collect();
        let path = folder.join(format!("{name}.dcm"));
        let file = Some(File::create_new(&path)?);
        Ok(Self { path, file })
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        // Windows removes no open file.
        self.file = None;
        let _ = fs::remove_file(&self.path);
    }
}

fn has_room(site: &Site, bytes: u64) -> bool {
    let free = site.library.available_space().unwrap_or(0);
    free >= bytes.saturating_add(site.reserve.load(Ordering::SeqCst))
}

fn written(e: &io::Error) -> Refusal {
    match e.kind() {
        io::ErrorKind::StorageFull => FULL,
        _ => FAILED,
    }
}

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Outcome<T> + Send + 'static,
) -> Outcome<T> {
    spawn_blocking(work).await.unwrap_or(Err(FAILED))
}

/// Writes the body into a file, neither longer nor slower than allowed.
async fn receive(asked: &Asked, mut body: Incoming, length: u64) -> Outcome<Part> {
    const BROKEN: Refusal = Refusal(400, "the request broke off");
    let site = asked.site.clone();
    let mut part = on_disk(move || match has_room(&site, length) {
        true => Part::new(&site).map_err(|e| written(&e)),
        false => Err(FULL),
    })
    .await?;
    let (mut done, mut looked) = (0, 0);
    let reading = async {
        loop {
            let next = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx));
            let next = timeout(STALLED, next).await;
            let Some(frame) = next.map_err(|_| Refusal(408, "this took too long"))? else {
                break;
            };
            let data = frame.map_err(|_| BROKEN)?.into_data().unwrap_or_default();
            done += data.len() as u64;
            if done > length {
                return Err(BROKEN);
            }
            let look = done - looked >= LOOK;
            if look {
                looked = done;
            }
            let site = asked.site.clone();
            part = on_disk(move || {
                if look && !has_room(&site, length - done) {
                    return Err(FULL);
                }
                let mut own = part;
                let file = own.file.as_mut().ok_or(FAILED)?;
                file.write_all(&data).map_err(|e| written(&e))?;
                Ok(own)
            })
            .await?;
        }
        match done == length {
            true => Ok(part),
            false => Err(BROKEN),
        }
    };
    let all = STALLED + Duration::from_secs(length / u64::from(SLOWEST));
    let read = timeout(all, reading).await;
    read.map_err(|_| Refusal(408, "this took too long"))?
}

/// `POST /api/upload`, whose body is one DICOM file.
pub(crate) async fn take(
    asked: &Asked,
    account: &Account,
    body: Incoming,
) -> Outcome<Response<Answer>> {
    if !account.upload {
        return Err(Refusal(403, "this account cannot bring files"));
    }
    let length = body.size_hint().exact();
    let length = length.ok_or(Refusal(411, "the length is missing"))?;
    if length > MOST {
        return Err(LARGE);
    }
    let _permit = asked.site.upload(account.id).await?;
    let part = receive(asked, body, length).await?;
    let (site, own, from) = (asked.site.clone(), account.clone(), asked.line.from);
    let what = on_disk(move || {
        let (study, what) = store(&site, &own, part)?;
        site.brought(&own.name, from, study);
        Ok(what)
    });
    let what = what.await?;
    Ok(json(&serde_json::json!({ "stored": what })))
}

/// What a file says about where it belongs, as the library reads it.
struct Says {
    study: String,
    object: String,
    /// Name, ID and birth date.
    patient: [String; 3],
    /// Day and time of the study, the digits one after the other.
    when: String,
}

impl Says {
    /// `None` for what the library could not tell apart from other objects.
    fn read(path: &Path) -> Option<Self> {
        let read = catch_unwind(|| {
            let file = DicomFile::open(path).ok()?;
            let own = |v: &Option<String>| {
                let text = v.as_deref().unwrap_or_default().chars();
                let text: String = text.filter(|c| !c.is_control()).collect();
                text.trim().to_owned()
            };
            let digits = |tags: [_; 3], most: usize| {
                let mut all = tags.iter().filter_map(|tag| {
                    let text = file.data_set().get(*tag)?.to_str().ok()?;
                    let whole = text.split('.').next().unwrap_or_default();
                    let whole = whole.chars().filter(char::is_ascii_digit);
                    Some(whole.take(most).collect::<String>()).filter(|d| !d.is_empty())
                });
                all.next().unwrap_or_default()
            };
            let meta = file.metadata();
            let [name, id, born] = [
                &meta.patient_name,
                &meta.patient_id,
                &meta.patient_birth_date,
            ]
            .map(own);
            let day = digits(
                [tags::STUDY_DATE, tags::SERIES_DATE, tags::ACQUISITION_DATE],
                8,
            );
            let time = digits(
                [tags::STUDY_TIME, tags::SERIES_TIME, tags::ACQUISITION_TIME],
                6,
            );
            Some(Self {
                study: own(&meta.study_instance_uid),
                object: own(&meta.sop_instance_uid),
                patient: [name, id, born],
                when: day + &time,
            })
        });
        let good = |uid: &str| crate::parse::uid(uid).is_ok();
        let read = read.ok().flatten();
        read.filter(|s| good(&s.study) && good(&s.object))
    }

    /// Another patient would make a second study with the same number, and an earlier time
    /// would change that of the study.
    fn fits(&self, row: &StudyRow) -> bool {
        let patient = [&row.patient_name, &row.patient_id, &row.patient_birth_date];
        let when = format!("{}{}", row.study_date, row.study_time);
        self.patient.iter().eq(patient) && (row.study_date.is_empty() || self.when >= when)
    }
}

/// Whether two files have the same bytes. `false` when one cannot be read.
fn same(a: &Path, b: &Path) -> bool {
    let differs = || -> io::Result<bool> {
        let [a, b] = [File::open(a)?, File::open(b)?];
        if a.metadata()?.len() != b.metadata()?.len() {
            return Ok(true);
        }
        let mut b = BufReader::with_capacity(PART, b).bytes();
        for byte in BufReader::with_capacity(PART, a).bytes() {
            if b.next().transpose()? != Some(byte?) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    matches!(differs(), Ok(false))
}

fn store(
    site: &Site,
    account: &Account,
    mut part: Part,
) -> Outcome<(viewer_library::StudyId, &'static str)> {
    if let Some(file) = part.file.take() {
        file.sync_all().map_err(|e| written(&e))?;
    }
    let says = Says::read(&part.path).ok_or(NO_DICOM)?;
    let uid = &says.study;
    // Two files of a new study at the same time would otherwise both find it missing.
    let _one = lock(&site.storing);
    let there = site.library.studies_by_study_instance_uid(uid);
    let there = there.map_err(|_| FAILED)?;
    let own = site.store.brought(uid).map_err(|_| FAILED)? == Some(account.id);
    if there.is_empty() {
        // Before it is in the library, where others could see it at once.
        site.store
            .set_brought(uid, account.id)
            .map_err(|_| FAILED)?;
    } else if !own {
        for row in &there {
            let row = site.library.separate_study(row.id).map_err(|_| FAILED)?;
            let may = row.map_or(Ok(true), |r| site.in_albums(account, &r))?;
            if !may {
                return Err(NOT_TAKEN);
            }
        }
    }
    let known = site.library.files_by_sop_instance_uid(&says.object);
    let mut known = known.map_err(|_| FAILED)?;
    known.retain(|f| there.iter().any(|row| row.id == f.study));
    if !known.is_empty() {
        let same = known.iter().find(|f| same(&f.path, &part.path));
        return same.map(|f| (f.study, "known")).ok_or(OTHER);
    }
    if !there.is_empty() && !there.iter().any(|row| says.fits(row)) {
        return Err(MISFIT);
    }
    let taken = match site.library.import_received(&part.path) {
        Ok(Received::Imported { study, .. }) => Ok((study, "new")),
        Ok(Received::Duplicate { study, .. }) => Ok((study, "known")),
        // It came in another way at this very moment.
        Ok(Received::Conflict { .. }) => Err(OTHER),
        Ok(Received::Quarantined(_)) => Err(NO_DICOM),
        Ok(Received::AlreadyTaken) => Err(BUSY),
        Err(Error::DiskFull) => Err(FULL),
        Err(_) => Err(FAILED),
    };
    if there.is_empty() && taken.is_err() {
        let _ = site.store.forget_brought(uid);
    }
    taken
}
