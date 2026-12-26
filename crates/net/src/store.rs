//! C-STORE SCU.

use crate::assoc::{Association, Context, Ctl, MAX_CONTEXTS};
use crate::command::{Command, elem, field};
use crate::dataset::{self, FileInfo};
use crate::error::{Error, ProtocolError, Result};
use crate::scu::{DicomClient, SendAs, uncompressed_context};
use crate::status::Status;
use crate::uid;
use std::io::{Cursor, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncSeekExt;
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;

/// Input of a [`Transcoder`].
#[derive(Clone, Debug)]
pub struct TranscodeRequest {
    pub path: PathBuf,
    pub from_transfer_syntax: String,
    /// Explicit or Implicit VR Little Endian, or the one of [`SendAs::Compressed`].
    pub to_transfer_syntax: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("transcoding failed")]
pub struct TranscodeError;

/// Decompresses files whose transfer syntax the peer does not accept, and compresses those that
/// are to be sent so.
///
/// Changing between uncompressed transfer syntaxes needs no transcoder.
pub trait Transcoder: Send + Sync + 'static {
    /// The data set of the file, without file meta information, encoded in
    /// `to_transfer_syntax`. Called on a thread where blocking is allowed.
    fn transcode(&self, request: &TranscodeRequest)
    -> std::result::Result<Vec<u8>, TranscodeError>;
}

/// What happened to one file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StoreOutcome {
    /// The peer answered. Check [`Status::is_accepted`].
    Answered {
        status: Status,
        /// Transfer syntax on the network.
        transfer_syntax: String,
    },
    /// Not a readable DICOM file.
    Unreadable,
    /// The peer accepts neither the source nor an uncompressed syntax for
    /// this SOP class.
    NotAccepted,
    /// Compressed in a way the peer does not accept, and no [`Transcoder`]
    /// was given.
    NeedsTranscoding,
    TranscodeFailed,
    /// The operation ended before the peer answered for this file.
    NotCompleted,
}

impl StoreOutcome {
    /// Whether the peer has the object now.
    pub fn is_accepted(&self) -> bool {
        matches!(self, Self::Answered { status, .. } if status.is_accepted())
    }
}

#[derive(Clone, Debug)]
pub struct StoreItem {
    pub path: PathBuf,
    pub outcome: StoreOutcome,
}

/// Result of [`DicomClient::store`], with one item per file, in order.
#[derive(Debug)]
pub struct StoreReport {
    pub items: Vec<StoreItem>,
    /// Why the operation ended early, if it did.
    pub interrupted: Option<Error>,
}

impl StoreReport {
    /// Whether the peer accepted every file.
    pub fn is_complete(&self) -> bool {
        self.interrupted.is_none() && self.accepted() == self.items.len()
    }

    /// Number of files stored by the peer.
    pub fn accepted(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.outcome.is_accepted())
            .count()
    }
}

/// The C-MOVE that objects are sent for.
#[derive(Clone, Debug)]
pub(crate) struct Originator {
    pub ae_title: String,
    pub message_id: u16,
}

type Contexts = Vec<(String, Vec<String>)>;

/// MPEG-2, MPEG-4 and HEVC.
fn is_video(ts: &str) -> bool {
    ts.starts_with("1.2.840.10008.1.2.4.10")
}

/// Add the contexts for a file: its own transfer syntax, and per SOP class an
/// uncompressed fallback, unless `send_as` says something else. `false` if they do not fit.
fn add_contexts(contexts: &mut Contexts, info: &FileInfo, send_as: &SendAs) -> bool {
    let one = |ts: &str| (info.sop_class.clone(), vec![ts.to_owned()]);
    let mut wanted = match send_as {
        SendAs::Uncompressed(ts) if !is_video(&info.transfer_syntax) => vec![one(ts)],
        _ => vec![
            one(&info.transfer_syntax),
            uncompressed_context(&info.sop_class),
        ],
    };
    if let SendAs::Compressed(ts) = send_as
        && dataset::is_uncompressed(&info.transfer_syntax)
    {
        wanted.push(one(ts));
    }
    let new: Vec<_> = wanted
        .into_iter()
        .filter(|c| !contexts.contains(c))
        .collect();
    let fits = contexts.len() + new.len() <= MAX_CONTEXTS;
    if fits {
        contexts.extend(new);
    }
    fits
}

impl DicomClient {
    /// C-STORE for a list of files. `on_item` is called after each of them.
    ///
    /// A failure of one file does not stop the others. `Err` means that no
    /// association could be established; later problems are reported in
    /// [`StoreReport::interrupted`] together with the results so far.
    pub async fn store(
        &self,
        files: &[PathBuf],
        transcoder: Option<Arc<dyn Transcoder>>,
        on_item: impl FnMut(&StoreItem) + Send,
        cancel: &CancellationToken,
    ) -> Result<StoreReport> {
        self.store_for(files, transcoder, None, on_item, cancel)
            .await
    }

    pub(crate) async fn store_for(
        &self,
        files: &[PathBuf],
        transcoder: Option<Arc<dyn Transcoder>>,
        originator: Option<Originator>,
        mut on_item: impl FnMut(&StoreItem) + Send,
        cancel: &CancellationToken,
    ) -> Result<StoreReport> {
        let infos = {
            let files = files.to_vec();
            let cancel = cancel.clone();
            spawn_blocking(move || {
                files
                    .iter()
                    .take_while(|_| !cancel.is_cancelled())
                    .map(|f| dataset::inspect(f).ok())
                    .collect::<Vec<_>>()
            })
            .await
            .map_err(|_| Error::Dataset)?
        };
        if infos.len() < files.len() {
            return Err(Error::Cancelled);
        }

        let mut outcomes = Vec::with_capacity(files.len());
        let mut report = |outcomes: &mut Vec<StoreItem>, outcome| {
            let item = StoreItem {
                path: files[outcomes.len()].clone(),
                outcome,
            };
            on_item(&item);
            outcomes.push(item);
        };
        let send_as = &self.config.send_as;
        let mut interrupted = None;
        let mut associated = false;
        while outcomes.len() < files.len() {
            let first = outcomes.len();
            let mut contexts = Contexts::new();
            let batch = infos[first..]
                .iter()
                .take_while(|info| {
                    info.as_ref()
                        .is_none_or(|info| add_contexts(&mut contexts, info, send_as))
                })
                .count();
            if contexts.is_empty() {
                for _ in 0..batch {
                    report(&mut outcomes, StoreOutcome::Unreadable);
                }
                continue;
            }
            let mut assoc = match self.associate(contexts, Vec::new(), cancel).await {
                Ok(assoc) => assoc,
                Err(e) if associated => {
                    interrupted = Some(e);
                    break;
                }
                Err(e) => return Err(e),
            };
            associated = true;
            let mut failure = None;
            for (i, message_id) in (first..first + batch).zip((1..=u16::MAX).cycle()) {
                let outcome = match &infos[i] {
                    None => StoreOutcome::Unreadable,
                    Some(info) => {
                        let transcoder = transcoder.as_ref();
                        let sending = Sending {
                            message_id,
                            path: &files[i],
                            info,
                            transcoder,
                            originator: originator.as_ref(),
                            send_as,
                        };
                        match sending.send(&mut assoc, cancel).await {
                            Ok(outcome) => outcome,
                            Err(e) => {
                                failure = Some(e);
                                break;
                            }
                        }
                    }
                };
                report(&mut outcomes, outcome);
            }
            match failure {
                None => assoc.release().await,
                // The file changed or disappeared while it was sent. The
                // message cannot be completed, but the next files can still
                // go over a new association.
                Some(Error::Storage(_)) => {
                    assoc.abort().await;
                    report(&mut outcomes, StoreOutcome::Unreadable);
                }
                Some(e) => {
                    assoc.abort().await;
                    interrupted = Some(e);
                    break;
                }
            }
        }
        while outcomes.len() < files.len() {
            report(&mut outcomes, StoreOutcome::NotCompleted);
        }
        Ok(StoreReport {
            items: outcomes,
            interrupted,
        })
    }
}

/// One object on its way.
pub(crate) struct Sending<'a> {
    pub message_id: u16,
    pub path: &'a Path,
    pub info: &'a FileInfo,
    pub transcoder: Option<&'a Arc<dyn Transcoder>>,
    pub originator: Option<&'a Originator>,
    pub send_as: &'a SendAs,
}

impl Sending<'_> {
    /// Send it, and wait for the answer.
    async fn send(
        &self,
        assoc: &mut Association,
        cancel: &CancellationToken,
    ) -> Result<StoreOutcome> {
        let context = match self.request(assoc, cancel).await? {
            Ok(context) => context,
            Err(outcome) => return Ok(outcome),
        };
        let mut ctl = Ctl::abort_on(cancel);
        let response = assoc
            .recv_response(&mut ctl, field::C_STORE_RQ, self.message_id)
            .await?;
        self.outcome(&response, context)
    }

    pub fn outcome(&self, response: &Command, context: Context) -> Result<StoreOutcome> {
        if response.has_data_set()? {
            return Err(ProtocolError::MalformedCommand.into());
        }
        Ok(StoreOutcome::Answered {
            status: response.status()?,
            transfer_syntax: context.transfer_syntax,
        })
    }

    /// Send it without waiting. The inner error is for what cannot be sent; nothing has gone
    /// over the association then.
    pub async fn request(
        &self,
        assoc: &mut Association,
        cancel: &CancellationToken,
    ) -> Result<std::result::Result<Context, StoreOutcome>> {
        let Self {
            message_id,
            path,
            info,
            transcoder,
            originator,
            send_as,
        } = *self;
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        // Found first: a reference to the association must not live across an
        // await, or the future could not move between threads.
        if !assoc.may_send(&info.sop_class) {
            return Ok(Err(StoreOutcome::NotAccepted));
        }
        let of_class = |c: &&Context| c.abstract_syntax == info.sop_class;
        let mut usable = assoc.contexts().iter().filter(of_class);
        let with = |ts: &str| usable.clone().find(|c| c.transfer_syntax == ts).cloned();
        let compressed = match send_as {
            SendAs::Compressed(ts) if dataset::is_uncompressed(&info.transfer_syntax) => with(ts),
            _ => None,
        };
        let unchanged = with(&info.transfer_syntax);
        let uncompressed = usable
            .find(|c| uid::UNCOMPRESSED.contains(&c.transfer_syntax.as_str()))
            .cloned();
        let mut request = Command::request(field::C_STORE_RQ, message_id, &info.sop_class)
            .uid(elem::AFFECTED_SOP_INSTANCE, &info.sop_instance)
            .u16(elem::PRIORITY, 0)
            .with_data_set();
        if let Some(by) = originator {
            request = request
                .ae(elem::MOVE_ORIGINATOR, &by.ae_title)
                .u16(elem::MOVE_ORIGINATOR_ID, by.message_id);
        }

        // Reports and other files that cannot be compressed go on below.
        if let (Some(context), Some(transcoder)) = (compressed, transcoder)
            && let Some(data) = transcoded(transcoder, path, info, &context).await
        {
            let len = data.len() as u64;
            assoc.send_command(context.id, &request).await?;
            assoc
                .send_dataset(context.id, &mut Cursor::new(data), len, Some(cancel))
                .await?;
            return Ok(Ok(context));
        }
        let context = if let Some(context) = unchanged {
            // The bytes of the file are sent unchanged.
            let mut file = tokio::fs::File::open(path).await.map_err(Error::Storage)?;
            file.seek(SeekFrom::Start(info.offset))
                .await
                .map_err(Error::Storage)?;
            assoc.send_command(context.id, &request).await?;
            assoc
                .send_dataset(context.id, &mut file, info.len, Some(cancel))
                .await?;
            context
        } else if let Some(context) = uncompressed {
            let encoded = if dataset::is_uncompressed(&info.transfer_syntax) {
                let (source, target) = (path.to_owned(), context.transfer_syntax.clone());
                let info = info.clone();
                let encode = move || dataset::reencode(&source, &info, &target).ok();
                spawn_blocking(encode).await.ok().flatten()
            } else if let Some(transcoder) = transcoder {
                transcoded(transcoder, path, info, &context).await
            } else {
                return Ok(Err(StoreOutcome::NeedsTranscoding));
            };
            let Some(data) = encoded.filter(|d| !d.is_empty()) else {
                return Ok(Err(StoreOutcome::TranscodeFailed));
            };
            let len = data.len() as u64;
            assoc.send_command(context.id, &request).await?;
            assoc
                .send_dataset(context.id, &mut Cursor::new(data), len, Some(cancel))
                .await?;
            context
        } else {
            return Ok(Err(StoreOutcome::NotAccepted));
        };

        Ok(Ok(context))
    }
}

async fn transcoded(
    transcoder: &Arc<dyn Transcoder>,
    path: &Path,
    info: &FileInfo,
    context: &Context,
) -> Option<Vec<u8>> {
    let transcoder = transcoder.clone();
    let request = TranscodeRequest {
        path: path.to_owned(),
        from_transfer_syntax: info.transfer_syntax.clone(),
        to_transfer_syntax: context.transfer_syntax.clone(),
    };
    let done = spawn_blocking(move || transcoder.transcode(&request).ok()).await;
    done.ok().flatten().filter(|d| !d.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(class: usize, ts: &str) -> FileInfo {
        FileInfo {
            sop_class: format!("1.2.{class}"),
            sop_instance: "1.2.3".into(),
            transfer_syntax: ts.into(),
            offset: 0,
            len: 0,
        }
    }

    #[test]
    fn contexts_are_shared_and_limited() {
        let (mut contexts, stored) = (Contexts::new(), SendAs::Stored);
        assert!(add_contexts(&mut contexts, &info(0, "1.9"), &stored));
        assert!(add_contexts(&mut contexts, &info(0, "1.9"), &stored));
        assert_eq!(contexts.len(), 2);
        assert!(add_contexts(&mut contexts, &info(0, "1.8"), &stored));
        assert_eq!(contexts.len(), 3);
        let added = (1..200)
            .take_while(|&c| add_contexts(&mut contexts, &info(c, "1.9"), &stored))
            .count();
        assert_eq!(added, 62);
        assert_eq!(contexts.len(), 127);
    }

    #[test]
    fn contexts_follow_how_it_is_sent() {
        let of = |ts: &str, how: &SendAs| {
            let mut contexts = Contexts::new();
            add_contexts(&mut contexts, &info(0, ts), how);
            let syntaxes = contexts.into_iter().map(|c| c.1.join("+"));
            syntaxes.collect::<Vec<_>>()
        };
        let both = uid::UNCOMPRESSED.join("+");
        let (j2k, rle) = ("1.2.840.10008.1.2.4.90", "1.2.840.10008.1.2.5");
        let video = "1.2.840.10008.1.2.4.102";
        let plain = SendAs::Uncompressed(uid::IMPLICIT_VR_LE.into());
        assert_eq!(of(uid::EXPLICIT_VR_LE, &plain), [uid::IMPLICIT_VR_LE]);
        assert_eq!(of(rle, &plain), [uid::IMPLICIT_VR_LE]);
        assert_eq!(of(video, &plain), [video, both.as_str()]);
        let small = SendAs::Compressed(j2k.into());
        let own = uid::EXPLICIT_VR_LE;
        assert_eq!(of(own, &small), [own, both.as_str(), j2k]);
        assert_eq!(of(rle, &small), [rle, both.as_str()]);
        assert_eq!(of(rle, &SendAs::Stored), [rle, both.as_str()]);
    }
}
