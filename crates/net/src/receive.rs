//! Receiving C-STORE requests into files, for the Store SCP and for C-GET.
//!
//! An object is streamed to `<directory>/.incoming/<random>.part`. Only when
//! it is complete, checked and accepted by the handler is it renamed to
//! `<directory>/<xx>/<random>.dcm`. File names are never derived from the
//! peer's data.

use crate::assoc::{Association, Ctl};
use crate::command::{Command, elem};
use crate::dataset::{Identity, scan_identity};
use crate::error::{Error, ProtocolError, Rejection, Result};
use crate::status::Status;
use crate::uid;
use dicom_object::meta::FileMetaTableBuilder;
use std::fs::{self, File, OpenOptions};
use std::future::{Future, ready};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, spawn_blocking};

const INCOMING: &str = ".incoming";
const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Where and how received objects are stored.
#[derive(Clone, Debug)]
pub struct StorageConfig {
    /// Created if missing.
    pub directory: PathBuf,
    /// The association is aborted when a data set exceeds this size.
    pub max_dataset_bytes: u64,
    /// Flush every file to the device before reporting success to the peer.
    pub durable: bool,
}

impl StorageConfig {
    /// Durable, with a limit of 4 GiB per data set.
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            max_dataset_bytes: 4 << 30,
            durable: true,
        }
    }

    /// Create the directories and remove partial files of crashed processes.
    pub(crate) async fn prepare(&self) -> Result<()> {
        let incoming = self.directory.join(INCOMING);
        blocking(move || {
            fs::create_dir_all(&incoming)?;
            for entry in fs::read_dir(&incoming)?.flatten() {
                let path = entry.path();
                let stale = path.extension().is_some_and(|e| e == "part")
                    && entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > STALE_AFTER));
                if stale {
                    let _ = fs::remove_file(path);
                }
            }
            Ok(())
        })
        .await
    }
}

/// A C-STORE request before its data set is received. All values are claims
/// of the peer; the UIDs are known to be syntactically valid.
#[derive(Clone, Debug)]
pub struct IncomingObject {
    /// AE title of the sender. For C-GET, of the queried node.
    pub peer_ae: String,
    /// Address of the other end of the connection, or `None` when the system
    /// could not tell. It may be that of a NAT router or a proxy, and the port
    /// is usually a temporary one.
    ///
    /// Like the AE title it is only a hint about who the sender is, and
    /// **never authentication**; use mutual TLS for that.
    pub peer_address: Option<SocketAddr>,
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    pub transfer_syntax: String,
}

/// A complete object in a temporary file.
#[derive(Clone, Debug)]
pub struct ReceivedObject {
    pub object: IncomingObject,
    /// DICOM file, only valid during [`StoreHandler::evaluate`].
    pub temp_path: PathBuf,
    /// Size of the data set, without the file header.
    pub dataset_bytes: u64,
}

/// An object under its final name.
#[derive(Clone, Debug)]
pub struct StoredObject {
    pub object: IncomingObject,
    pub path: PathBuf,
    pub dataset_bytes: u64,
}

/// Decision about a received object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Move the object into the storage directory.
    Keep,
    /// Delete it and answer with this status. Use [`Status::SUCCESS`] for
    /// duplicates of objects which are already stored.
    Discard(Status),
}

/// What happened to an association with an [`crate::ScpServer`].
///
/// Has nothing from the objects that were transferred. The AE title is a claim
/// of the peer and, like the address, no authentication; a peer can put any
/// text of 16 characters there, so think before writing it to a log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssociationEvent {
    /// The same for the events of one association, and not used again by this
    /// server.
    pub association: u64,
    pub peer_address: SocketAddr,
    pub calling_ae: String,
    pub kind: AssociationEventKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssociationEventKind {
    Opened,
    /// Was never open. The only event of this association.
    Rejected(Rejection),
    /// The last event of an association that was open.
    Closed {
        /// Objects that were accepted.
        objects: usize,
        end: AssociationEnd,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssociationEnd {
    /// The peer was done.
    Released,
    AbortedByPeer,
    ConnectionLost,
    /// By this side, after an error or a timeout, or as the server stops.
    Aborted,
}

/// Decides what happens to received objects. Called concurrently for
/// different associations.
pub trait StoreHandler: Send + Sync + 'static {
    /// Called before the data set is received. An error refuses the object
    /// with this status.
    fn begin(
        &self,
        _object: &IncomingObject,
    ) -> impl Future<Output = std::result::Result<(), Status>> + Send {
        ready(Ok(()))
    }

    /// Called with the complete, closed temporary file.
    fn evaluate(&self, _object: &ReceivedObject) -> impl Future<Output = Verdict> + Send {
        ready(Verdict::Keep)
    }

    /// Called when the file has its final name, before the peer gets the
    /// returned status. The file is the handler's now: it may move or delete
    /// it. If the status is a failure and the file is still there, it is
    /// deleted. The peer gets the status in any case.
    fn stored(&self, object: StoredObject) -> impl Future<Output = Status> + Send;

    /// Called by an [`crate::ScpServer`] when an association was opened,
    /// rejected or closed; not for C-GET. Must return at once.
    ///
    /// Connections that end before that, for example during the TLS handshake,
    /// or that are dropped because far too many are open, have no events.
    fn association(&self, _event: &AssociationEvent) {}
}

impl<H: StoreHandler> StoreHandler for Arc<H> {
    fn begin(
        &self,
        object: &IncomingObject,
    ) -> impl Future<Output = std::result::Result<(), Status>> + Send {
        (**self).begin(object)
    }

    fn evaluate(&self, object: &ReceivedObject) -> impl Future<Output = Verdict> + Send {
        (**self).evaluate(object)
    }

    fn stored(&self, object: StoredObject) -> impl Future<Output = Status> + Send {
        (**self).stored(object)
    }

    fn association(&self, event: &AssociationEvent) {
        (**self).association(event);
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(f)
        .await
        .map_err(|_| Error::Storage(io::Error::other("storage task failed")))?
        .map_err(Error::Storage)
}

/// A file which is deleted unless it is renamed.
struct TempFile(Option<PathBuf>);

impl TempFile {
    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new(""))
    }

    fn rename(mut self, target: &Path) -> io::Result<()> {
        fs::rename(self.path(), target)?;
        self.0 = None;
        Ok(())
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0
            && let Err(e) = fs::remove_file(path)
        {
            tracing::warn!("could not remove a partial file: {}", e.kind());
        }
    }
}

enum Message {
    Data(Vec<u8>),
    Finish,
}

/// Writes a temporary file on a blocking thread, which owns the file. If the
/// writer goes away without [`Writer::finish`], for example because its task
/// was cancelled, the thread closes and deletes the file.
struct Writer {
    sender: mpsc::Sender<Message>,
    thread: JoinHandle<io::Result<Option<(TempFile, Identity)>>>,
}

impl Writer {
    fn start(config: &StorageConfig, object: &IncomingObject) -> Result<Self> {
        let header = file_header(object)?;
        let path = config
            .directory
            .join(INCOMING)
            .join(format!("{}.part", uuid::Uuid::new_v4().simple()));
        let durable = config.durable;
        let transfer_syntax = object.transfer_syntax.clone();
        let (sender, mut receiver) = mpsc::channel(8);
        let thread = spawn_blocking(move || {
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            // Declared before the file, and so dropped after it: Windows can
            // only delete closed files.
            let mut temp = TempFile(None);
            let file = options.open(&path)?;
            temp.0 = Some(path);
            let mut file = BufWriter::with_capacity(256 * 1024, file);
            file.write_all(&header)?;
            loop {
                match receiver.blocking_recv() {
                    Some(Message::Data(data)) => file.write_all(&data)?,
                    Some(Message::Finish) => break,
                    None => return Ok(None),
                }
            }
            let mut file: File = file.into_inner().map_err(io::IntoInnerError::into_error)?;
            if durable {
                file.sync_all()?;
            }
            let end = file.seek(SeekFrom::End(0))?;
            let identity = scan_identity(&file, header.len() as u64, end, &transfer_syntax)?;
            drop(file);
            Ok(Some((temp, identity)))
        });
        Ok(Self { sender, thread })
    }

    /// `false` if the thread has failed; [`Writer::finish`] tells why.
    async fn write(&self, data: Vec<u8>) -> bool {
        self.sender.send(Message::Data(data)).await.is_ok()
    }

    async fn finish(self) -> io::Result<(TempFile, Identity)> {
        let _ = self.sender.send(Message::Finish).await;
        drop(self.sender);
        self.thread
            .await
            .map_err(io::Error::other)??
            .ok_or_else(|| io::Error::other("storage task ended early"))
    }

    /// Delete the file, and return when it is gone.
    async fn discard(self) {
        drop(self.sender);
        let _ = self.thread.await;
    }
}

/// Preamble, magic code and file meta information.
fn file_header(object: &IncomingObject) -> Result<Vec<u8>> {
    let meta = FileMetaTableBuilder::new()
        .media_storage_sop_class_uid(&object.sop_class_uid)
        .media_storage_sop_instance_uid(&object.sop_instance_uid)
        .transfer_syntax(&object.transfer_syntax)
        .implementation_class_uid(dicom_ul::IMPLEMENTATION_CLASS_UID)
        .implementation_version_name(dicom_ul::IMPLEMENTATION_VERSION_NAME)
        .source_application_entity_title(&object.peer_ae)
        .build()
        .map_err(|_| Error::Dataset)?;
    let mut out = vec![0; 128];
    out.extend_from_slice(b"DICM");
    meta.write(&mut out).map_err(|_| Error::Dataset)?;
    Ok(out)
}

fn storage_status(e: &io::Error) -> Status {
    tracing::error!("could not store a received object: {}", e.kind());
    Status::OUT_OF_RESOURCES
}

pub(crate) struct Receiver<H> {
    config: StorageConfig,
    handler: Arc<H>,
}

impl<H: StoreHandler> Receiver<H> {
    pub fn new(config: StorageConfig, handler: Arc<H>) -> Self {
        Self { config, handler }
    }

    pub fn handler(&self) -> &H {
        &self.handler
    }

    /// Receive the data set of a C-STORE request and send the response.
    /// After an error no file is left and the association must be aborted.
    pub async fn receive(
        &self,
        assoc: &mut Association,
        context_id: u8,
        request: &Command,
        ctl: &mut Ctl<'_>,
    ) -> Result<Status> {
        request.message_id()?;
        let has_data = request.has_data_set()?;
        let context = assoc.context(context_id)?.clone();
        let object = IncomingObject {
            peer_ae: assoc.peer_ae().to_owned(),
            peer_address: assoc.peer_address(),
            sop_class_uid: request
                .get_uid(elem::AFFECTED_SOP_CLASS)
                .unwrap_or_default()
                .to_owned(),
            sop_instance_uid: request
                .get_uid(elem::AFFECTED_SOP_INSTANCE)
                .unwrap_or_default()
                .to_owned(),
            transfer_syntax: context.transfer_syntax,
        };
        let admission = if object.sop_class_uid != context.abstract_syntax {
            Err(Status::SOP_CLASS_NOT_SUPPORTED)
        } else if !uid::is_valid(&object.sop_instance_uid) {
            Err(Status::INVALID_SOP_INSTANCE)
        } else if !has_data {
            Err(Status::CANNOT_UNDERSTAND)
        } else {
            self.handler.begin(&object).await
        };
        let status = match admission {
            Ok(()) => self.receive_data(assoc, context_id, object, ctl).await?,
            Err(status) => {
                if has_data {
                    drain(assoc, context_id, self.config.max_dataset_bytes, ctl).await?;
                }
                status
            }
        };
        assoc
            .send_command(context_id, &request.response(status)?)
            .await?;
        Ok(status)
    }

    async fn receive_data(
        &self,
        assoc: &mut Association,
        context_id: u8,
        object: IncomingObject,
        ctl: &mut Ctl<'_>,
    ) -> Result<Status> {
        let writer = Writer::start(&self.config, &object)?;
        let max = self.config.max_dataset_bytes;
        let mut size = 0u64;
        let mut writable = true;
        loop {
            let fragment = assoc.recv_data(context_id, ctl).await;
            let result = fragment.and_then(|(data, last)| {
                size += data.len() as u64;
                if size > max {
                    return Err(Error::DatasetTooLarge);
                }
                Ok((data, last))
            });
            let (data, last) = match result {
                Ok(fragment) => fragment,
                Err(e) => {
                    writer.discard().await;
                    return Err(e);
                }
            };
            // After a storage failure the rest is skipped, so that the peer
            // gets a status instead of an abort.
            if writable && !data.is_empty() {
                writable = writer.write(data).await;
            }
            if last {
                break;
            }
        }
        let (temp, identity) = match writer.finish().await {
            Ok(done) => done,
            Err(e) => return Ok(storage_status(&e)),
        };
        match identity {
            Identity::Unknown => {}
            Identity::Found {
                sop_class,
                sop_instance,
            } if sop_class == object.sop_class_uid && sop_instance == object.sop_instance_uid => {}
            Identity::Found { .. } | Identity::Missing => return Ok(Status::DATASET_MISMATCH),
            Identity::Malformed => return Ok(Status::CANNOT_UNDERSTAND),
        }
        let received = ReceivedObject {
            object,
            temp_path: temp.path().to_owned(),
            dataset_bytes: size,
        };
        if let Verdict::Discard(status) = self.handler.evaluate(&received).await {
            return Ok(status);
        }
        let path = match self.commit(temp).await {
            Ok(path) => path,
            Err(Error::Storage(e)) => return Ok(storage_status(&e)),
            Err(e) => return Err(e),
        };
        let status = self
            .handler
            .stored(StoredObject {
                object: received.object,
                path: path.clone(),
                dataset_bytes: size,
            })
            .await;
        if !status.is_accepted() {
            let removed = spawn_blocking(move || fs::remove_file(path)).await;
            if let Ok(Err(e)) = removed
                && e.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!("could not remove a refused object: {}", e.kind());
            }
        }
        Ok(status)
    }

    async fn commit(&self, temp: TempFile) -> Result<PathBuf> {
        let name = uuid::Uuid::new_v4().simple().to_string();
        // Spread over 256 directories to keep each of them small.
        let directory = self.config.directory.join(&name[..2]);
        #[cfg_attr(not(unix), allow(unused_variables))]
        let durable = self.config.durable;
        blocking(move || {
            fs::create_dir_all(&directory)?;
            let target = directory.join(format!("{name}.dcm"));
            temp.rename(&target)?;
            // NTFS journals the rename; elsewhere the directory needs a sync.
            #[cfg(unix)]
            if durable {
                File::open(&directory)?.sync_all()?;
            }
            Ok(target)
        })
        .await
    }
}

/// Skip a data set of at most `max` bytes.
pub(crate) async fn drain(
    assoc: &mut Association,
    context: u8,
    max: u64,
    ctl: &mut Ctl<'_>,
) -> Result<()> {
    let mut size = 0;
    loop {
        let (data, last) = assoc.recv_data(context, ctl).await?;
        size += data.len() as u64;
        if size > max {
            return Err(Error::DatasetTooLarge);
        }
        if last {
            return Ok(());
        }
    }
}

/// Answer a request which is not C-STORE: C-ECHO, or a refusal.
pub(crate) async fn answer_other(
    assoc: &mut Association,
    context: u8,
    request: &Command,
    ctl: &mut Ctl<'_>,
) -> Result<()> {
    use crate::command::field;
    let command = request.command_field()?;
    if command == field::C_CANCEL_RQ {
        return Ok(()); // Late cancel of a completed operation.
    }
    if command & field::RESPONSE != 0 {
        return Err(ProtocolError::UnexpectedCommand.into());
    }
    let status = if command != field::C_ECHO_RQ {
        Status::UNRECOGNIZED_OPERATION
    } else if assoc.context(context)?.abstract_syntax != uid::VERIFICATION {
        Status::SOP_CLASS_NOT_SUPPORTED
    } else {
        Status::SUCCESS
    };
    const MAX_IDENTIFIER: u64 = 1024 * 1024;
    refuse(assoc, context, request, status, MAX_IDENTIFIER, ctl).await
}

/// Skip the data set of a request, of at most `max` bytes, and answer with this status.
pub(crate) async fn refuse(
    assoc: &mut Association,
    context: u8,
    request: &Command,
    status: Status,
    max: u64,
    ctl: &mut Ctl<'_>,
) -> Result<()> {
    if request.has_data_set()? {
        drain(assoc, context, max, ctl).await?;
    }
    assoc
        .send_command(context, &request.response(status)?)
        .await
}
