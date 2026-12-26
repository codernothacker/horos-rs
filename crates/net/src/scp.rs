//! Verification and Storage SCP, and the way to the answers of [`crate::serve`].

use crate::assoc::{self, Association, Ctl, Limits, Policy};
use crate::command::field;
use crate::error::{Error, Rejection, Result};
use crate::receive::{
    AssociationEnd, AssociationEvent, AssociationEventKind, Receiver, StorageConfig, StoreHandler,
    answer_other, refuse,
};
use crate::serve::{self, Answering, Archive, Caller, ServeLimits};
use crate::status::Status;
use crate::tls::TlsServer;
use crate::uid;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet, spawn_blocking};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

/// Settings of an [`ScpServer`]. Start from [`ScpConfig::new`].
#[derive(Clone, Debug)]
pub struct ScpConfig {
    pub ae_title: String,
    /// `127.0.0.1:11112` by default. Listening on other interfaces exposes
    /// the server to the network and should go with
    /// [`ScpConfig::allowed_calling_aes`] and TLS.
    pub bind: SocketAddr,
    pub storage: StorageConfig,
    /// Take objects. Without it only the peers that the [`Archive`] knows get in.
    pub receives: bool,
    /// For answering, see [`ScpServer::bind_with`].
    pub serve: ServeLimits,
    /// Take objects only from these calling AE titles. `None` accepts all. This is **not
    /// authentication**, as any peer can claim any title; use mutual TLS where
    /// that matters.
    pub allowed_calling_aes: Option<Vec<String>>,
    /// Reject associations which are addressed to another AE title.
    pub require_called_ae: bool,
    /// Further associations are rejected with "local limit exceeded".
    pub max_associations: usize,
    /// Largest P-DATA PDU accepted, clamped to 4 KiB ..= 1 MiB.
    pub max_pdu: u32,
    /// Time for the TLS handshake, and again for the association request.
    pub association_timeout: Duration,
    /// Longest wait for the next PDU of an open association.
    pub idle_timeout: Duration,
    pub write_timeout: Duration,
    /// Time given to objects in transfer by [`ScpServer::shutdown`].
    pub shutdown_grace: Duration,
    /// Accepted SOP classes besides the storage classes of the standard.
    pub extra_sop_classes: Vec<String>,
    /// Accepted transfer syntaxes, most preferred first.
    pub transfer_syntaxes: Vec<String>,
    pub tls: Option<TlsServer>,
}

impl ScpConfig {
    pub fn new(ae_title: impl Into<String>, storage: StorageConfig) -> Self {
        Self {
            ae_title: ae_title.into(),
            bind: (Ipv4Addr::LOCALHOST, 11112).into(),
            storage,
            receives: true,
            serve: ServeLimits::default(),
            allowed_calling_aes: None,
            require_called_ae: false,
            max_associations: 16,
            max_pdu: assoc::DEFAULT_PDU,
            association_timeout: Duration::from_secs(30),
            idle_timeout: Duration::from_secs(60),
            write_timeout: Duration::from_secs(30),
            shutdown_grace: Duration::from_secs(5),
            extra_sop_classes: Vec::new(),
            transfer_syntaxes: uid::UNCOMPRESSED
                .iter()
                .chain(uid::COMPRESSED)
                .map(|&t| t.to_owned())
                .collect(),
            tls: None,
        }
    }

    fn limits(&self) -> Limits {
        Limits {
            max_pdu: self.max_pdu,
            association: self.association_timeout,
            read: self.idle_timeout,
            write: self.write_timeout,
        }
    }
}

/// What one peer may do.
struct Admission<'a> {
    config: &'a ScpConfig,
    answering: Option<&'a Answering>,
    peer: SocketAddr,
    /// Send us objects.
    stores: bool,
    /// Search and retrieve.
    serves: bool,
    /// It wanted to search or retrieve, and may not.
    turned_away: AtomicBool,
}

impl Policy for Admission<'_> {
    async fn check(&mut self, calling_ae: &str, called_ae: &str) -> Result<(), Rejection> {
        let config = self.config;
        let allowed = config.allowed_calling_aes.as_ref();
        self.stores =
            config.receives && allowed.is_none_or(|all| all.iter().any(|a| a.trim() == calling_ae));
        if let Some(answering) = self.answering {
            let (archive, caller) = (
                answering.archive.clone(),
                Caller {
                    ae_title: calling_ae.to_owned(),
                    address: self.peer,
                },
            );
            // It may look up the name of a host.
            let known = spawn_blocking(move || archive.knows(&caller));
            let known = timeout(config.association_timeout, known).await;
            self.serves = matches!(known, Ok(Ok(true)));
        }
        if !self.stores && !self.serves {
            return Err(Rejection::CallingAeNotRecognized);
        }
        if config.require_called_ae && called_ae != config.ae_title.trim() {
            return Err(Rejection::CalledAeNotRecognized);
        }
        Ok(())
    }

    fn supports(&self, abstract_syntax: &str, sends: bool) -> bool {
        if !self.serves && serve::is_model(abstract_syntax) {
            self.turned_away.store(true, Ordering::Relaxed);
        }
        let object = || {
            uid::is_standard_storage_class(abstract_syntax)
                || self
                    .config
                    .extra_sop_classes
                    .iter()
                    .any(|c| c == abstract_syntax)
        };
        abstract_syntax == uid::VERIFICATION
            || self.serves && serve::is_model(abstract_syntax)
            || (self.stores || self.serves && sends) && object()
    }

    fn sends(&self, _abstract_syntax: &str) -> bool {
        self.serves
    }

    fn choose<'p>(&self, abstract_syntax: &str, proposed: &'p [String]) -> Option<&'p str> {
        let find = |ts: &str| proposed.iter().map(String::as_str).find(|p| *p == ts);
        if abstract_syntax == uid::VERIFICATION || serve::is_model(abstract_syntax) {
            return uid::UNCOMPRESSED.iter().find_map(|ts| find(ts));
        }
        self.config.transfer_syntaxes.iter().find_map(|ts| find(ts))
    }
}

/// A running SCP: Verification, Storage, and with an [`Archive`] Query/Retrieve.
///
/// Dropping it stops the server without waiting; use
/// [`ScpServer::shutdown`] to wait until everything is closed.
#[derive(Debug)]
pub struct ScpServer {
    local_addr: SocketAddr,
    /// No new associations, idle ones are closed.
    stop: CancellationToken,
    /// Transfers are aborted as well.
    kill: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl ScpServer {
    /// Prepare the storage directory, bind and start serving.
    pub async fn bind<H: StoreHandler>(config: ScpConfig, handler: H) -> Result<Self> {
        Self::bind_with(config, handler, None).await
    }

    /// The same, and answer the searches and retrieves of the peers that `archive` knows.
    pub async fn bind_with<H: StoreHandler>(
        config: ScpConfig,
        handler: H,
        archive: Option<Arc<dyn Archive>>,
    ) -> Result<Self> {
        uid::check_ae(&config.ae_title)?;
        if config.max_associations == 0 || config.max_associations > 1024 {
            return Err(Error::InvalidArgument(
                "max_associations must be between 1 and 1024",
            ));
        }
        if config.receives {
            config.storage.prepare().await?;
        }
        let listener = TcpListener::bind(config.bind)
            .await
            .map_err(Error::Network)?;
        let local_addr = listener.local_addr().map_err(Error::Network)?;
        tracing::info!(%local_addr, tls = config.tls.is_some(), "DICOM SCP is listening");
        let stop = CancellationToken::new();
        let kill = CancellationToken::new();
        let service = Service::new(config, handler, archive, (stop.clone(), kill.clone()));
        Ok(Self {
            local_addr,
            stop,
            kill,
            task: Some(tokio::spawn(run(listener, Arc::new(service)))),
        })
    }

    /// The bound address, with the actual port if 0 was requested.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Stop listening and close idle associations at once, let transfers of
    /// single objects finish within the grace period, then abort the rest. No
    /// partial file is left when this returns.
    pub async fn shutdown(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for ScpServer {
    fn drop(&mut self) {
        // After `shutdown` there is nothing left to cancel. If `shutdown` was
        // itself dropped, this ends the grace period.
        self.stop.cancel();
        self.kill.cancel();
    }
}

pub(crate) struct Service<H> {
    config: ScpConfig,
    receiver: Receiver<H>,
    answering: Option<Answering>,
    stop: CancellationToken,
    kill: CancellationToken,
}

async fn run<H: StoreHandler>(listener: TcpListener, service: Arc<Service<H>>) {
    let max = service.config.max_associations;
    let slots = Arc::new(Semaphore::new(max));
    // Connections over the limit get a proper rejection, up to a point.
    let overflow = Arc::new(Semaphore::new(max));
    let mut tasks = JoinSet::new();
    let mut association = 0;
    loop {
        let accepted = tokio::select! {
            biased;
            () = service.stop.cancelled() => break,
            Some(_) = tasks.join_next() => continue,
            accepted = listener.accept() => accepted,
        };
        let (stream, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => {
                // Usually out of file descriptors, or a connection which is
                // already gone. Do not spin on the former.
                tracing::warn!("accept failed: {}", e.kind());
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let (permit, busy) = match slots.clone().try_acquire_owned() {
            Ok(permit) => (permit, false),
            Err(_) => match overflow.clone().try_acquire_owned() {
                Ok(permit) => (permit, true),
                Err(_) => continue,
            },
        };
        association += 1;
        let service = service.clone();
        tasks.spawn(async move {
            let _permit = permit;
            match service.serve(stream, peer, association, busy).await {
                Ok(count) => tracing::info!(%peer, count, "association finished"),
                Err(e) => tracing::warn!(%peer, "association ended: {e}"),
            }
        });
    }
    drop(listener);
    let all_done = async |tasks: &mut JoinSet<()>| while tasks.join_next().await.is_some() {};
    tokio::select! {
        () = all_done(&mut tasks) => return,
        () = tokio::time::sleep(service.config.shutdown_grace) => {}
        () = service.kill.cancelled() => {}
    }
    service.kill.cancel();
    // Only a handler which does not return can still be running after this.
    if tokio::time::timeout(Duration::from_secs(10), all_done(&mut tasks))
        .await
        .is_err()
    {
        tasks.shutdown().await;
    }
}

/// Reports the end of an open association, whatever way it ends.
struct Open<'a, H: StoreHandler> {
    handler: &'a H,
    event: AssociationEvent,
    objects: usize,
    end: AssociationEnd,
}

impl<'a, H: StoreHandler> Open<'a, H> {
    fn new(handler: &'a H, event: AssociationEvent) -> Self {
        handler.association(&event);
        Self {
            handler,
            event,
            objects: 0,
            end: AssociationEnd::Aborted,
        }
    }
}

impl<H: StoreHandler> Drop for Open<'_, H> {
    fn drop(&mut self) {
        self.event.kind = AssociationEventKind::Closed {
            objects: self.objects,
            end: self.end,
        };
        self.handler.association(&self.event);
    }
}

impl<H: StoreHandler> Service<H> {
    /// With the tokens that stop it and end everything.
    pub fn new(
        config: ScpConfig,
        handler: H,
        archive: Option<Arc<dyn Archive>>,
        (stop, kill): (CancellationToken, CancellationToken),
    ) -> Self {
        Self {
            receiver: Receiver::new(config.storage.clone(), Arc::new(handler)),
            answering: archive.map(|a| Answering::new(a, config.serve.clone())),
            config,
            stop,
            kill,
        }
    }

    /// Serve one connection and return the number of objects received.
    async fn serve(
        &self,
        stream: TcpStream,
        peer_address: SocketAddr,
        association: u64,
        busy: bool,
    ) -> Result<usize> {
        let _ = stream.set_nodelay(true);
        let io: Box<dyn assoc::Io> = match &self.config.tls {
            None => Box::new(stream),
            Some(tls) => tokio::select! {
                () = self.stop.cancelled() => return Err(Error::Cancelled),
                tls = tls.accept(stream, self.config.association_timeout) => Box::new(tls?),
            },
        };
        self.talk(io, peer_address, association, busy).await
    }

    /// The same over a connection that is ready.
    pub async fn talk(
        &self,
        io: Box<dyn assoc::Io>,
        peer_address: SocketAddr,
        association: u64,
        busy: bool,
    ) -> Result<usize> {
        let limits = self.config.limits();
        let handler = self.receiver.handler();
        let event = |calling_ae, kind| AssociationEvent {
            association,
            peer_address,
            calling_ae,
            kind,
        };
        let mut admission = Admission {
            config: &self.config,
            answering: self.answering.as_ref(),
            peer: peer_address,
            stores: false,
            serves: false,
            turned_away: AtomicBool::new(false),
        };
        let accepted =
            Association::accept(io, peer_address, &mut admission, busy, limits, &self.stop).await;
        let mut assoc = match accepted {
            Ok(assoc) => assoc,
            Err((e, calling_ae)) => {
                if let Error::Rejected(reason) = e {
                    let kind = AssociationEventKind::Rejected(reason);
                    handler.association(&event(calling_ae, kind));
                }
                return Err(e);
            }
        };
        let opened = event(assoc.peer_ae().to_owned(), AssociationEventKind::Opened);
        let mut open = Open::new(handler, opened);
        let ended = self
            .messages(&mut assoc, &admission, &mut open.objects)
            .await;
        // Some that only send propose everything they know.
        if let Some(answering) = &self.answering
            && admission.turned_away.into_inner()
            && open.objects == 0
        {
            let caller = Caller {
                ae_title: assoc.peer_ae().to_owned(),
                address: peer_address,
            };
            answering.turned_away(caller);
        }
        match ended {
            Ok(()) => {
                open.end = AssociationEnd::Released;
                assoc.confirm_release().await?;
            }
            Err(e @ Error::PeerAborted(_)) => {
                open.end = AssociationEnd::AbortedByPeer;
                return Err(e);
            }
            Err(e @ Error::ConnectionClosed) => {
                open.end = AssociationEnd::ConnectionLost;
                return Err(e);
            }
            Err(e) => {
                assoc.abort().await;
                return Err(e);
            }
        }
        Ok(open.objects)
    }

    async fn messages(
        &self,
        assoc: &mut Association,
        admission: &Admission<'_>,
        count: &mut usize,
    ) -> Result<()> {
        loop {
            let mut idle = Ctl::abort_on(&self.stop);
            let Some((context, request)) = assoc.recv_command(&mut idle).await? else {
                return Ok(());
            };
            let mut busy = Ctl::abort_on(&self.kill);
            let command = request.command_field()?;
            if command == field::C_STORE_RQ {
                if !admission.stores {
                    let status = Status::NOT_AUTHORIZED;
                    let max = self.config.storage.max_dataset_bytes;
                    refuse(assoc, context, &request, status, max, &mut busy).await?;
                    continue;
                }
                let status = self
                    .receiver
                    .receive(assoc, context, &request, &mut busy)
                    .await?;
                if status.is_accepted() {
                    *count += 1;
                } else {
                    tracing::warn!("object refused: {status}");
                }
                continue;
            }
            // The contexts are only there when the peer may ask.
            if let Some(answering) = self.answering.as_ref().filter(|_| admission.serves)
                && serve::asks(assoc.context(context)?, command)
            {
                let caller = Caller {
                    ae_title: assoc.peer_ae().to_owned(),
                    address: admission.peer,
                };
                answering
                    .answer(assoc, context, &request, &caller, &self.stop)
                    .await?;
                continue;
            }
            answer_other(assoc, context, &request, &mut busy).await?;
        }
    }
}
