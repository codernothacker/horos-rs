//! Nodes that are reached over the web: searching with QIDO-RS, and retrieving with WADO-RS and
//! WADO-URI (PS3.18).
//!
//! Nothing that a server sends is trusted. Objects are stored under names of our own, only
//! when they belong to the study that was asked for, and then go the same way as those that
//! arrive over DICOM connections.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::panic::catch_unwind;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dicom_core::Tag;
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use serde::de::{Deserializer, IgnoredAny, SeqAccess, Visitor};
use tempfile::NamedTempFile;
use tokio::task::spawn_blocking;
use viewer_dicom_core::DicomFile;
use viewer_fetch::{
    About, Address, Ask, Cannot, Error as Failed, Fetch, Limits, Login, Parts, Sink, Split,
    boundary,
};
use viewer_net::{CancellationToken, IncomingObject, Query, RetrieveTarget, Status, StoredObject};

use crate::db::lock;
use crate::error::Reason;
use crate::model::*;
use crate::receive::Source;
use crate::retrieve::Tracker;
use crate::service::Shared;
use crate::values;

/// Rows of one answer.
const PAGE: u32 = 500;
/// No list of this many rows is larger.
const MOST_JSON: u64 = 16 << 20;
/// As for objects that arrive over DICOM connections.
const MOST_OBJECT: u64 = 4 << 30;
/// Of one study.
const MOST_OBJECTS: usize = 200_000;
/// At once with WADO-URI, where every object is a connection of its own.
const LINES: usize = 4;

/// Work that waits for a server, until it is done or not wanted any more.
async fn waiting<T: Send + 'static>(
    cancel: &CancellationToken,
    work: impl FnOnce(&AtomicBool) -> Result<T, Reason> + Send + 'static,
) -> Result<T, Reason> {
    let flag = Arc::new(AtomicBool::new(false));
    let own = flag.clone();
    let mut task = spawn_blocking(move || work(&own));
    loop {
        tokio::select! {
            done = &mut task => return done.map_err(|_| Reason::Internal)?,
            () = cancel.cancelled(), if !flag.load(Ordering::Relaxed) => {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// The web service of a node, with what is needed to ask it.
struct Service {
    base: Address,
    login: Option<Login>,
    pin: Option<[u8; 32]>,
    plain: bool,
}

impl Service {
    fn of(web: &NodeWeb) -> Result<Self, Reason> {
        let base: Address = web.address.parse().map_err(|_| Reason::InvalidSettings)?;
        if web.has_open_login() {
            return Err(Reason::OpenLogin);
        }
        let login = match web.user.is_empty() && web.password.is_empty() {
            true => None,
            false => Some(Login {
                user: web.user.clone(),
                password: web.password.open().ok_or(Reason::Login)?,
            }),
        };
        Ok(Self {
            base,
            login,
            pin: web.certificate,
            plain: web.plain,
        })
    }

    fn get(
        &self,
        address: &Address,
        accept: &str,
        limits: Limits,
        free: &dyn Fn() -> io::Result<u64>,
        out: &mut dyn Sink,
        cancel: &AtomicBool,
    ) -> Result<u64, Failed> {
        Fetch {
            address,
            login: self.login.as_ref(),
            ask: Ask {
                accept,
                pin: self.pin,
            },
            plain: self.plain,
            stays: true,
            limits,
            free,
            cancel,
            progress: &|_, _| {},
        }
        .run(out)
    }
}

/// Short answers that are not kept in a file.
struct Text {
    bytes: Vec<u8>,
    about: About,
}

impl Write for Text {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Sink for Text {
    fn begin(&mut self, about: &About) -> io::Result<()> {
        self.about = about.clone();
        Ok(())
    }
}

fn text_limits() -> Limits {
    Limits {
        download: MOST_JSON,
        free: 0,
        total: Duration::from_secs(300),
        ..Limits::default()
    }
}

// Searching

/// What is looked for below the address of a service.
#[derive(Clone)]
pub(crate) struct Wanted {
    /// Of a study, for its series.
    pub study: Option<String>,
    /// What has to hold.
    pub keys: Vec<(Tag, String)>,
}

/// One answer: its rows, and whether there are more.
fn page(
    service: &Service,
    wanted: &Wanted,
    offset: u32,
    limit: u32,
    cancel: &AtomicBool,
) -> Result<(Vec<Option<InMemDicomObject>>, bool), Reason> {
    let hex = |tag: &Tag| format!("{:04X}{:04X}", tag.0, tag.1);
    let mut asks: Vec<(String, String)> = Vec::new();
    asks.extend(wanted.keys.iter().map(|(tag, v)| (hex(tag), v.clone())));
    if wanted.study.is_none() {
        asks.push(("includefield".into(), hex(&tags::STUDY_DESCRIPTION)));
    }
    asks.push(("limit".into(), limit.to_string()));
    if offset > 0 {
        asks.push(("offset".into(), offset.to_string()));
    }
    let asks: Vec<_> = asks.iter().map(|a| (a.0.as_str(), a.1.as_str())).collect();
    let steps = match &wanted.study {
        Some(study) => vec!["studies", study, "series"],
        None => vec!["studies"],
    };
    let address = service.base.below(&steps, &asks)?;
    let mut out = Text {
        bytes: Vec::new(),
        about: About::default(),
    };
    let free = || Ok(u64::MAX);
    let accept = "application/dicom+json, application/json;q=0.9";
    match service.get(&address, accept, text_limits(), &free, &mut out, cancel) {
        // Without content, as an empty list may be answered.
        Err(Failed::Empty) => return Ok((Vec::new(), false)),
        Err(Failed::Status(404 | 410)) if wanted.study.is_some() => {
            return Err(Reason::NothingFound);
        }
        done => done?,
    };
    let rows = catch_unwind(|| first_rows(&out.bytes, limit as usize));
    match rows {
        Ok(Some((rows, more))) => Ok((rows, more || out.about.more)),
        _ => Err(Reason::NotWeb),
    }
}

/// `None` for a row that is no object of DICOM.
type Rows = Vec<Option<InMemDicomObject>>;

/// The first rows of an answer, and whether it has more of them. One after the other, so that
/// a server that sends far too many costs no more than what was asked for.
fn first_rows(json: &[u8], most: usize) -> Option<(Rows, bool)> {
    struct First<'a> {
        rows: &'a mut Rows,
        most: usize,
        more: &'a mut bool,
    }
    impl<'de> Visitor<'de> for First<'_> {
        type Value = ();

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a list")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut all: A) -> Result<(), A::Error> {
            while self.rows.len() < self.most {
                let Some(row) = all.next_element::<serde_json::Value>()? else {
                    return Ok(());
                };
                self.rows.push(dicom_json::from_value(row).ok());
            }
            if all.next_element::<IgnoredAny>()?.is_some() {
                *self.more = true;
                // Ends the reading. What follows is not looked at.
                return Err(serde::de::Error::custom("enough"));
            }
            Ok(())
        }
    }
    let (mut rows, mut more) = (Vec::new(), false);
    let mut from = serde_json::Deserializer::from_slice(json);
    let first = First {
        rows: &mut rows,
        most,
        more: &mut more,
    };
    let read = from.deserialize_seq(first).and_then(|()| from.end());
    (more || read.is_ok()).then_some((rows, more))
}

fn first_uid(rows: &[Option<InMemDicomObject>], series: bool) -> Option<String> {
    let tag = match series {
        true => tags::SERIES_INSTANCE_UID,
        false => tags::STUDY_INSTANCE_UID,
    };
    Some(values::text(rows.first()?.as_ref()?, tag))
}

/// `on_match` gets `None` for a row that cannot be read. The answer also says whether the
/// server has more that it did not give.
pub(crate) async fn find_each(
    web: &NodeWeb,
    wanted: &Wanted,
    limit: Option<u32>,
    mut on_match: impl FnMut(Option<InMemDicomObject>) -> ControlFlow<()> + Send,
    cancel: &CancellationToken,
) -> Result<(Status, bool), Reason> {
    let service = Arc::new(Service::of(web)?);
    // One more, to know whether there are more.
    let size = limit.map_or(PAGE, |l| l.saturating_add(1).min(PAGE));
    let mut offset = 0u32;
    let mut begun = HashSet::new();
    loop {
        let (service, own) = (service.clone(), wanted.clone());
        let work = move |flag: &AtomicBool| page(&service, &own, offset, size, flag);
        let (rows, more) = waiting(cancel, work).await?;
        let count = rows.len() as u32;
        // Some servers do not know "offset" and begin again each time.
        let first = first_uid(&rows, wanted.study.is_some());
        if count == 0 {
            return Ok((Status::SUCCESS, false));
        }
        if !begun.insert(first) {
            return Ok((Status::SUCCESS, true));
        }
        for row in rows {
            if on_match(row).is_break() {
                return Ok((Status::CANCEL, false));
            }
        }
        if !more && count != size {
            return Ok((Status::SUCCESS, false));
        }
        offset = offset.saturating_add(count);
    }
}

/// Whether the service is there and lets us in.
pub(crate) async fn test(web: &NodeWeb, cancel: &CancellationToken) -> Result<(), Reason> {
    let service = Service::of(web)?;
    if web.query {
        let wanted = Wanted {
            study: None,
            keys: Vec::new(),
        };
        let work = move |flag: &AtomicBool| page(&service, &wanted, 0, 1, flag);
        return waiting(cancel, work).await.map(drop);
    }
    // It may do nothing but retrieve, so whatever it says to an empty question will do.
    let work = move |flag: &AtomicBool| {
        let mut out = Text {
            bytes: Vec::new(),
            about: About::default(),
        };
        let free = || Ok(u64::MAX);
        match service.get(&service.base, "*/*", text_limits(), &free, &mut out, flag) {
            Ok(_)
            | Err(Failed::Status(_) | Failed::WebPage | Failed::Empty | Failed::TooLarge(_)) => {
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    };
    waiting(cancel, work).await
}

// Retrieving

/// Where the objects of one retrieve go.
struct Intake<'a> {
    shared: &'a Shared,
    tracker: &'a Arc<Tracker>,
    /// Of the node, for the origin.
    ae_title: String,
}

/// Why an object is not stored. Travels through [`io::Error`].
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Refused(Reason);

fn refused(reason: Reason) -> io::Error {
    io::Error::other(Refused(reason))
}

/// What a sink has refused, or what went wrong before it.
fn reason(e: Failed) -> Reason {
    let Failed::Io(e) = e else { return e.into() };
    let inner = e.get_ref();
    if let Some(Refused(reason)) = inner.and_then(|i| i.downcast_ref()) {
        return *reason;
    }
    match inner.and_then(|i| i.downcast_ref()) {
        Some(Cannot::Large) => Reason::TooLarge,
        Some(_) => Reason::OtherObjects,
        None => Reason::Storage,
    }
}

impl Intake<'_> {
    /// A file that the library does not see yet.
    fn file(&self) -> io::Result<NamedTempFile> {
        let folder = self.shared.library.incoming_dir().join(".incoming");
        fs::create_dir_all(&folder)?;
        let mut name = tempfile::Builder::new();
        name.prefix("").suffix(".part").rand_bytes(24);
        name.tempfile_in(folder)
    }

    fn free(&self) -> io::Result<u64> {
        fs4::available_space(self.shared.library.root())
    }

    /// A whole file, when it is what was asked for. `object` is what it has to be, if that is
    /// known.
    fn store(&self, file: NamedTempFile, object: Option<&str>) -> io::Result<()> {
        let part = file.into_temp_path();
        let read = catch_unwind(|| {
            let file = DicomFile::open(&part).ok()?;
            let text = |tag| values::text(file.data_set(), tag);
            Some([
                text(tags::STUDY_INSTANCE_UID),
                text(tags::SERIES_INSTANCE_UID),
                text(tags::SOP_INSTANCE_UID),
                text(tags::SOP_CLASS_UID),
            ])
        });
        let Some([study, series, sop, class]) = read.ok().flatten() else {
            return Err(refused(Reason::OtherObjects));
        };
        let other = !self.tracker.wants(&study, &series)
            || sop.is_empty()
            || object.is_some_and(|wanted| wanted != sop);
        if other {
            return Err(refused(Reason::OtherObjects));
        }
        let name = part.file_stem().map(|n| n.to_string_lossy() + ".dcm");
        let name = name.ok_or_else(|| refused(Reason::Internal))?;
        let path = self.shared.library.incoming_dir().join(&*name);
        fs::File::options().write(true).open(&part)?.sync_all()?;
        part.persist_noclobber(&path).map_err(|e| e.error)?;
        let object = StoredObject {
            object: IncomingObject {
                peer_ae: self.ae_title.clone(),
                peer_address: None,
                sop_class_uid: class,
                sop_instance_uid: sop,
                transfer_syntax: String::new(),
            },
            path,
            dataset_bytes: 0,
        };
        let source = Source::Get(self.tracker.clone());
        let status = self.shared.take_in(&object, &source);
        if status.is_accepted() {
            return Ok(());
        }
        let _ = fs::remove_file(&object.path);
        // One bad object does not keep the others away, but a full disk does.
        match status {
            Status::OUT_OF_RESOURCES => Err(refused(Reason::DiskFull)),
            _ => Ok(()),
        }
    }
}

/// Takes an answer of many objects apart as it arrives.
struct Many<'a> {
    parts: Files<'a>,
    split: Option<Split>,
}

struct Files<'a> {
    intake: Intake<'a>,
    open: Option<io::BufWriter<NamedTempFile>>,
}

fn is_dicom(kind: &str) -> bool {
    let name = kind.split(';').next().unwrap_or_default().trim();
    name.is_empty() || name.eq_ignore_ascii_case("application/dicom")
}

impl Parts for Files<'_> {
    fn begin(&mut self, kind: &str) -> io::Result<()> {
        if !is_dicom(kind) {
            return Err(refused(Reason::OtherObjects));
        }
        self.open = Some(io::BufWriter::new(self.intake.file()?));
        Ok(())
    }

    fn bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        match &mut self.open {
            Some(file) => file.write_all(bytes),
            None => Err(refused(Reason::Internal)),
        }
    }

    fn end(&mut self) -> io::Result<()> {
        let file = self.open.take().ok_or_else(|| refused(Reason::Internal))?;
        let file = file.into_inner().map_err(io::IntoInnerError::into_error)?;
        self.intake.store(file, None)
    }
}

impl Write for Many<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.split {
            Some(split) => split.take(bytes, &mut self.parts)?,
            None => self.parts.bytes(bytes)?,
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Sink for Many<'_> {
    fn begin(&mut self, about: &About) -> io::Result<()> {
        match boundary(&about.kind) {
            Some(boundary) => {
                self.split = Some(Split::new(&boundary, MOST_OBJECTS as u32, MOST_OBJECT));
                Ok(())
            }
            // A single object may come without a wrapping.
            None if !about.kind.is_empty() && is_dicom(&about.kind) => self.parts.begin(""),
            None => Err(refused(Reason::NotWeb)),
        }
    }
}

/// How many objects the server had.
fn all_at_once(
    service: &Service,
    target: &RetrieveTarget,
    intake: Intake<'_>,
    flag: &AtomicBool,
) -> Result<u32, Reason> {
    let steps = match target {
        RetrieveTarget::Study { study_uid } => vec!["studies", study_uid],
        RetrieveTarget::Series {
            study_uid,
            series_uid,
        } => vec!["studies", study_uid, "series", series_uid],
        RetrieveTarget::Images { .. } => return Err(Reason::Internal),
    };
    let address = service.base.below(&steps, &[])?;
    let mut out = Many {
        parts: Files { intake, open: None },
        split: None,
    };
    let root = out.parts.intake.shared.library.root().to_owned();
    let free = || fs4::available_space(&root);
    let mut get = |accept: &str| {
        let limits = Limits::default();
        service.get(&address, accept, limits, &free, &mut out, flag)
    };
    // As it is stored there; not every server understands that.
    let kind = "multipart/related; type=\"application/dicom\"";
    let done = match get(&format!("{kind}; transfer-syntax=*")) {
        Err(Failed::Status(400 | 406)) => get(kind),
        done => done,
    };
    match done {
        Err(Failed::Status(404 | 410) | Failed::Empty) => return Err(Reason::NothingFound),
        Err(e) => return Err(reason(e)),
        Ok(_) => {}
    }
    match &out.split {
        Some(split) if !split.is_whole() => Err(Reason::ConnectionLost),
        Some(split) => Ok(split.parts()),
        None => out
            .parts
            .end()
            .map(|()| 1)
            .map_err(|e| reason(Failed::Io(e))),
    }
}

/// Series and object.
type Object = (String, String);

/// What is missing is counted, and only what concerns all of them ends it.
fn one_by_one(
    service: &Service,
    study: &str,
    objects: &[Object],
    intake: &Intake<'_>,
    flag: &AtomicBool,
) -> Result<(), Reason> {
    let (next, failed) = (AtomicUsize::new(0), Mutex::new(None));
    let over = AtomicBool::new(false);
    let one = |(series, object): &Object| -> Result<(), Reason> {
        let asks = [
            ("requestType", "WADO"),
            ("studyUID", study),
            ("seriesUID", series),
            ("objectUID", object),
            ("contentType", "application/dicom"),
        ];
        let address = service.base.below(&[], &asks)?;
        let mut file = intake.file().map_err(|_| Reason::Storage)?;
        let limits = Limits {
            download: MOST_OBJECT,
            ..Limits::default()
        };
        let accept = "application/dicom";
        let free = || intake.free();
        match service.get(&address, accept, limits, &free, file.as_file_mut(), flag) {
            Err(Failed::Status(_) | Failed::Empty | Failed::WebPage) => {
                intake.tracker.add(object, false);
                Ok(())
            }
            Err(e) => Err(reason(e)),
            Ok(_) => match intake.store(file, Some(object)) {
                Ok(()) => Ok(()),
                Err(e) => match reason(Failed::Io(e)) {
                    Reason::OtherObjects => {
                        intake.tracker.add(object, false);
                        Ok(())
                    }
                    reason => Err(reason),
                },
            },
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..LINES.min(objects.len()) {
            scope.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    let Some(object) = objects.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        return;
                    };
                    if let Err(reason) = one(object) {
                        over.store(true, Ordering::Relaxed);
                        lock(&failed).get_or_insert(reason);
                    }
                }
            });
        }
    });
    match lock(&failed).take() {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

/// The objects of a study or series, as the node names them over its DICOM connection.
async fn list(
    shared: &Arc<Shared>,
    node: &NodeConfig,
    study: &str,
    series: Option<&str>,
    cancel: &CancellationToken,
) -> Result<Vec<Object>, Reason> {
    let client = shared.client(node).await?;
    let find = async |query: Query, tag: Tag, most: usize| {
        let mut found = Vec::new();
        let mut known = HashSet::new();
        let on_match = |object: InMemDicomObject| {
            let uid = values::text(&object, tag);
            if viewer_net::uid::is_valid(&uid) && known.insert(uid.clone()) {
                found.push(uid);
            }
            match found.len() >= most {
                true => ControlFlow::Break(()),
                false => ControlFlow::Continue(()),
            }
        };
        let status = client.find_each(&query, on_match, cancel).await;
        match status.map_err(|e| Reason::of(&e))? {
            _ if found.len() >= most => Err(Reason::TooLarge),
            Status::SUCCESS => Ok(found),
            status => Err(Reason::Answer(status.code())),
        }
    };
    let all = match series {
        Some(series) => vec![series.to_owned()],
        None => find(Query::series(study), tags::SERIES_INSTANCE_UID, 10_000).await?,
    };
    let mut out = Vec::new();
    for series in all {
        let left = MOST_OBJECTS - out.len();
        let query = Query::images(study, &series);
        let found = find(query, tags::SOP_INSTANCE_UID, left).await?;
        out.extend(found.into_iter().map(|uid| (series.clone(), uid)));
    }
    Ok(out)
}

pub(crate) async fn fetch(
    shared: &Arc<Shared>,
    node: &NodeConfig,
    target: &RetrieveTarget,
    tracker: &Arc<Tracker>,
    cancel: &CancellationToken,
) -> Result<Status, Reason> {
    let web = node.web.as_ref().ok_or(Reason::InvalidSettings)?;
    let service = Service::of(web)?;
    let (own, tracker, title) = (shared.clone(), tracker.clone(), node.ae_title.clone());
    let target = target.clone();
    if node.retrieve == RetrieveMethod::WadoRs {
        let work = move |flag: &AtomicBool| {
            let intake = Intake {
                shared: &own,
                tracker: &tracker,
                ae_title: title,
            };
            let count = all_at_once(&service, &target, intake, flag)?;
            tracker.announce(count);
            Ok(Status::SUCCESS)
        };
        return waiting(cancel, work).await;
    }
    let (study, series) = match target {
        RetrieveTarget::Study { study_uid } => (study_uid, None),
        RetrieveTarget::Series {
            study_uid,
            series_uid,
        } => (study_uid, Some(series_uid)),
        RetrieveTarget::Images { .. } => return Err(Reason::Internal),
    };
    let objects = list(shared, node, &study, series.as_deref(), cancel).await?;
    tracker.announce(objects.len() as u32);
    let work = move |flag: &AtomicBool| {
        let intake = Intake {
            shared: &own,
            tracker: &tracker,
            ae_title: title,
        };
        one_by_one(&service, &study, &objects, &intake, flag)?;
        Ok(Status::SUCCESS)
    };
    waiting(cancel, work).await
}
