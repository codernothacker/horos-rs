//! Two services in one process, plus scripted and bad peers. Loopback only.

mod answer;
mod auto;
mod conditions;
mod content;
mod crash;
#[cfg(unix)]
mod dcmtk;
mod disk;
mod hostile;
mod large;
mod options;
mod peer;
mod privacy;
mod query;
mod receive;
mod reopen;
mod routing;
mod send;
mod settings;
mod tls;
mod transcode;
mod wado;

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::InMemDicomObject;
use dicom_object::meta::FileMetaTableBuilder;
use tempfile::TempDir;
use viewer_library::{ImportOptions, Library, StudyId, StudyQuery, StudyRow};
use viewer_net::{
    CancellationToken, ClientConfig, DicomClient, IncomingObject, RemoteNode, ScpConfig, ScpServer,
    Status, StorageConfig, StoreHandler, StoreOutcome, StoreReport, StoredObject,
};

use crate::receive::Store;
use crate::*;

pub const EXPLICIT: &str = uids::EXPLICIT_VR_LITTLE_ENDIAN;
pub const IMPLICIT: &str = uids::IMPLICIT_VR_LITTLE_ENDIAN;

pub fn sop_uid(study: u32, series: u32, image: u32) -> String {
    format!("1.2.826.0.1.3680043.10.999.{study}.{series}.{image}")
}

pub fn study_uid(study: u32) -> String {
    format!("1.2.826.0.1.3680043.10.999.{study}")
}

pub fn series_uid(study: u32, series: u32) -> String {
    format!("1.2.826.0.1.3680043.10.999.{study}.{series}")
}

/// An 8x8 CT slice.
pub fn slice(study: u32, series: u32, image: u32) -> InMemDicomObject {
    let us = |tag: Tag, v: u16| DataElement::new(tag, VR::US, PrimitiveValue::from(v));
    let pixels: Vec<u16> = (0..64).map(|v| (v * 7 + image) as u16).collect();
    InMemDicomObject::from_element_iter([
        DataElement::new(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE),
        DataElement::new(
            tags::SOP_INSTANCE_UID,
            VR::UI,
            sop_uid(study, series, image),
        ),
        DataElement::new(tags::STUDY_DATE, VR::DA, "20240115"),
        DataElement::new(tags::MODALITY, VR::CS, "CT"),
        DataElement::new(tags::PATIENT_NAME, VR::PN, format!("Test^Patient{study}")),
        DataElement::new(tags::PATIENT_ID, VR::LO, format!("ID{study}")),
        DataElement::new(tags::STUDY_INSTANCE_UID, VR::UI, study_uid(study)),
        DataElement::new(tags::SERIES_INSTANCE_UID, VR::UI, series_uid(study, series)),
        DataElement::new(tags::SERIES_NUMBER, VR::IS, series.to_string()),
        DataElement::new(tags::INSTANCE_NUMBER, VR::IS, image.to_string()),
        DataElement::new(
            tags::IMAGE_POSITION_PATIENT,
            VR::DS,
            format!("0\\0\\{image}"),
        ),
        DataElement::new(tags::IMAGE_ORIENTATION_PATIENT, VR::DS, "1\\0\\0\\0\\1\\0"),
        DataElement::new(tags::PIXEL_SPACING, VR::DS, "1\\1"),
        DataElement::new(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2"),
        us(tags::SAMPLES_PER_PIXEL, 1),
        us(tags::ROWS, 8),
        us(tags::COLUMNS, 8),
        us(tags::BITS_ALLOCATED, 16),
        us(tags::BITS_STORED, 16),
        us(tags::HIGH_BIT, 15),
        us(tags::PIXEL_REPRESENTATION, 0),
        DataElement::new(tags::PIXEL_DATA, VR::OW, PrimitiveValue::U16(pixels.into())),
    ])
}

/// A structured report, without pixels.
pub fn report(study: u32, series: u32, image: u32) -> InMemDicomObject {
    let mut o = InMemDicomObject::from_element_iter(
        slice(study, series, image)
            .into_iter()
            .filter(|e| e.header().tag.0 != 0x0028 && e.header().tag != tags::PIXEL_DATA),
    );
    set(
        &mut o,
        tags::SOP_CLASS_UID,
        VR::UI,
        uids::BASIC_TEXT_SR_STORAGE,
    );
    set(&mut o, tags::MODALITY, VR::CS, "SR");
    o
}

pub fn set(o: &mut InMemDicomObject, tag: Tag, vr: VR, value: &str) {
    o.put(DataElement::new(tag, vr, value));
}

pub fn write(dir: &Path, name: &str, object: &InMemDicomObject, ts: &str) -> PathBuf {
    let path = dir.join(name);
    object
        .clone()
        .with_meta(FileMetaTableBuilder::new().transfer_syntax(ts))
        .unwrap()
        .write_to_file(&path)
        .unwrap();
    path
}

/// Slices 1 to `n` of series 1.
pub fn write_study(dir: &Path, study: u32, n: u32) -> Vec<PathBuf> {
    let one = |i| write(dir, &format!("{study}-{i}"), &slice(study, 1, i), EXPLICIT);
    (1..=n).map(one).collect()
}

pub fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

pub fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

#[track_caller]
pub fn wait_for(what: &str, condition: impl Fn() -> bool) {
    wait_long(what, Duration::from_secs(30), condition);
}

#[track_caller]
pub fn wait_long(what: &str, limit: Duration, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < limit, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A library with its service.
pub struct Side {
    pub service: PacsService,
    pub library: Library,
    pub dir: Arc<TempDir>,
}

impl Side {
    pub fn new() -> Self {
        Self::at(Arc::new(tempfile::tempdir().unwrap()))
    }

    pub fn at(dir: Arc<TempDir>) -> Self {
        Self::with(dir, Store::new)
    }

    pub fn with(dir: Arc<TempDir>, store: impl FnOnce(&Library) -> Store) -> Self {
        capture_tracing();
        let library = Library::open(dir.path().join("library")).unwrap();
        let store = store(&library);
        Self {
            service: PacsService::open_with(library.clone(), store).unwrap(),
            library,
            dir,
        }
    }

    /// Close and open again.
    pub fn restart(self) -> Self {
        let dir = self.close();
        Self::at(dir)
    }

    pub fn close(self) -> Arc<TempDir> {
        assert!(self.service.shutdown());
        self.dir
    }

    /// Listen on a free loopback port and return it.
    pub fn listen(&self, ae: &str) -> u16 {
        let mut settings = self.service.settings();
        settings.ae_title = ae.into();
        settings.listener.enabled = true;
        settings.listener.port = free_port();
        self.service.set_settings(&settings).unwrap();
        self.wait_listening()
    }

    /// Answer nodes on another free loopback port.
    pub fn answer(&self, ae: &str) -> u16 {
        let mut settings = self.service.settings();
        settings.ae_title = ae.into();
        settings.listener.answers = true;
        let port = free_port();
        settings.listener.port = port;
        self.service.set_settings(&settings).unwrap();
        // It may have listened at another one before.
        wait_for("the new port", || match self.service.listener_state() {
            ListenerState::Running { address, .. } => address.port() == port,
            _ => false,
        });
        port
    }

    pub fn wait_listening(&self) -> u16 {
        wait_for("the listener", || {
            matches!(self.service.listener_state(), ListenerState::Running { .. })
        });
        match self.service.listener_state() {
            ListenerState::Running { address, .. } => address.port(),
            state => panic!("{state:?}"),
        }
    }

    pub fn quick_retries(&self, max_attempts: u32) {
        let mut settings = self.service.settings();
        settings.retry = RetryPolicy {
            first_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(400),
            max_attempts,
        };
        self.service.set_settings(&settings).unwrap();
    }

    pub fn node(&self, name: &str, port: u16, ae: &str) -> NodeId {
        let config = NodeConfig::new(name, "127.0.0.1", port, ae);
        self.service.add_node(&config).unwrap()
    }

    pub fn studies(&self) -> Vec<StudyRow> {
        self.library.studies(&StudyQuery::default()).unwrap().rows
    }

    pub fn image_count(&self) -> u32 {
        self.studies().iter().map(|s| s.image_count).sum()
    }

    /// As a user would, telling the service about it.
    pub fn import(&self, paths: &[PathBuf]) -> StudyId {
        let job = self
            .library
            .import(paths.to_vec(), ImportOptions::default());
        let summary = job.unwrap().wait().unwrap();
        assert_eq!(summary.failed, 0);
        self.service.note_imported(&summary.studies).unwrap();
        summary.studies[0]
    }

    pub fn job(&self, id: JobId) -> SendJob {
        self.service.send_job(id).unwrap()
    }

    pub fn finished(&self, id: JobId) -> SendJob {
        wait_for("a send job", || self.job(id).counts.is_finished());
        self.job(id)
    }

    pub fn activity(&self, kind: ActivityKind) -> Vec<Activity> {
        let all = self.service.activity(1000).unwrap();
        all.into_iter().filter(|a| a.kind == kind).collect()
    }
}

pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

pub fn client(port: u16, our_ae: &str) -> DicomClient {
    let remote = RemoteNode::new("127.0.0.1", port, "ANY");
    DicomClient::new(ClientConfig::new(our_ae), remote)
}

/// Send files over one association.
pub fn store(port: u16, our_ae: &str, paths: &[PathBuf]) -> StoreReport {
    let token = CancellationToken::new();
    let client = client(port, our_ae);
    let sending = client.store(paths, None, |_| {}, &token);
    runtime().block_on(sending).unwrap()
}

pub fn statuses(report: &StoreReport) -> Vec<u16> {
    assert!(report.interrupted.is_none(), "{:?}", report.interrupted);
    let items = report.items.iter().map(|i| match &i.outcome {
        StoreOutcome::Answered { status, .. } => status.code(),
        other => panic!("{other:?}"),
    });
    items.collect()
}

type Answer = Box<dyn Fn(usize) -> Status + Send + Sync>;

/// A node that is not ours: takes objects and answers as told.
pub struct Sink {
    pub port: u16,
    pub uids: Arc<Mutex<Vec<String>>>,
    dir: TempDir,
    server: Option<ScpServer>,
    runtime: tokio::runtime::Runtime,
}

struct SinkHandler {
    uids: Arc<Mutex<Vec<String>>>,
    answer: Answer,
    delay: Duration,
    seen: std::sync::atomic::AtomicUsize,
}

impl StoreHandler for SinkHandler {
    async fn begin(&self, _: &IncomingObject) -> Result<(), Status> {
        tokio::time::sleep(self.delay).await;
        Ok(())
    }

    async fn stored(&self, object: StoredObject) -> Status {
        let n = self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let status = (self.answer)(n);
        if status.is_accepted() {
            self.uids
                .lock()
                .unwrap()
                .push(object.object.sop_instance_uid);
        }
        status
    }
}

impl Sink {
    pub fn new() -> Self {
        Self::with(free_port(), Duration::ZERO, None, |_| Status::SUCCESS)
    }

    pub fn uncompressed_only() -> Self {
        let uncompressed = vec![EXPLICIT.to_owned(), IMPLICIT.to_owned()];
        let answer = |_| Status::SUCCESS;
        Self::start(
            free_port(),
            Duration::ZERO,
            None,
            Some(uncompressed),
            answer,
        )
    }

    /// `answer` gets the number of objects before this one.
    pub fn with(
        port: u16,
        delay: Duration,
        allowed: Option<Vec<String>>,
        answer: impl Fn(usize) -> Status + Send + Sync + 'static,
    ) -> Self {
        Self::start(port, delay, allowed, None, answer)
    }

    fn start(
        port: u16,
        delay: Duration,
        allowed: Option<Vec<String>>,
        transfer_syntaxes: Option<Vec<String>>,
        answer: impl Fn(usize) -> Status + Send + Sync + 'static,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let uids: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut storage = StorageConfig::new(dir.path());
        storage.durable = false;
        let mut config = ScpConfig::new("SINK", storage);
        config.bind = SocketAddr::from(([127, 0, 0, 1], port));
        config.allowed_calling_aes = allowed;
        if let Some(list) = transfer_syntaxes {
            config.transfer_syntaxes = list;
        }
        config.shutdown_grace = Duration::from_millis(100);
        let handler = SinkHandler {
            uids: uids.clone(),
            answer: Box::new(answer),
            delay,
            seen: Default::default(),
        };
        let runtime = runtime();
        let server = runtime.block_on(ScpServer::bind(config, handler)).unwrap();
        Self {
            port,
            uids,
            dir,
            server: Some(server),
            runtime,
        }
    }

    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    pub fn count(&self) -> usize {
        self.uids.lock().unwrap().len()
    }

    pub fn distinct(&self) -> usize {
        let mut uids = self.uids.lock().unwrap().clone();
        uids.sort();
        uids.dedup();
        uids.len()
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            self.runtime.block_on(server.shutdown());
        }
    }
}

// Tracing output of all tests, for the privacy test.

pub static TRACED: Mutex<String> = Mutex::new(String::new());

struct Capture;

impl tracing::field::Visit for &Capture {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        TRACED
            .lock()
            .unwrap()
            .push_str(&format!("{field}={value:?}\n"));
    }
}

impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        span.record(&mut &Self);
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut &Self);
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut &Self);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

fn capture_tracing() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| tracing::subscriber::set_global_default(Capture).unwrap());
}
