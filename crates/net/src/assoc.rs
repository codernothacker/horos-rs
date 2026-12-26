//! Association state machine shared by the SCU and SCP sides.
//!
//! PDUs are encoded and decoded by `dicom-ul`. The association types of that
//! crate are not used: in 0.10.1 they have no timeout around the TLS
//! handshake, report any failed negotiation as a TLS problem once TLS support
//! is compiled in, cannot reject for local limits, and print PDU content in
//! errors.

use crate::command::Command;
use crate::error::{Error, ProtocolError, Rejection, Result, TimeoutKind};
use crate::uid;
use bytes::{Buf, BytesMut};
use dicom_ul::pdu::{
    AbortRQSource, AssociationAC, AssociationRQ, PDataValue, PDataValueType,
    PresentationContextProposed, PresentationContextResult, PresentationContextResultReason,
    RequestorRoles, UserVariableItem,
};
use dicom_ul::{Pdu, pdu};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::CancellationToken;

/// Limits for the P-DATA-TF length we announce.
pub(crate) const MIN_PDU: u32 = 4096;
pub(crate) const MAX_PDU: u32 = 1024 * 1024;
pub(crate) const DEFAULT_PDU: u32 = 128 * 1024;
/// Limit for all other PDUs. 128 contexts with many syntaxes fit.
const MAX_CONTROL_PDU: u32 = 256 * 1024;
/// Never send larger PDUs, whatever the peer allows.
const MAX_SENT_PDU: u32 = 128 * 1024;
const MAX_COMMAND: usize = 64 * 1024;
/// Presentation context ids are the odd numbers up to 255.
pub(crate) const MAX_CONTEXTS: usize = 128;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// An accepted presentation context.
#[derive(Clone)]
pub(crate) struct Context {
    pub id: u8,
    pub abstract_syntax: String,
    pub transfer_syntax: String,
}

/// How an operation reacts to its cancellation token.
pub(crate) struct Ctl<'a> {
    token: &'a CancellationToken,
    /// Context and message id for a C-CANCEL-RQ. Without it the operation
    /// ends at once and the caller aborts the association.
    cancel_rq: Option<(u8, u16)>,
    grace: Duration,
    deadline: Option<Instant>,
}

impl<'a> Ctl<'a> {
    pub fn abort_on(token: &'a CancellationToken) -> Self {
        Self {
            token,
            cancel_rq: None,
            grace: Duration::ZERO,
            deadline: None,
        }
    }

    /// Send a C-CANCEL-RQ, then allow `grace` for the final response.
    pub fn c_cancel(
        token: &'a CancellationToken,
        context: u8,
        message_id: u16,
        grace: Duration,
    ) -> Self {
        Self {
            token,
            cancel_rq: Some((context, message_id)),
            grace,
            deadline: None,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub max_pdu: u32,
    pub association: Duration,
    pub read: Duration,
    pub write: Duration,
}

pub(crate) struct Proposal {
    pub calling_ae: String,
    pub called_ae: String,
    /// Abstract syntax and transfer syntaxes.
    pub contexts: Vec<(String, Vec<String>)>,
    /// SOP classes for which we want to be SCP on our own association.
    pub scp_roles: Vec<String>,
}

/// Acceptor policy.
pub(crate) trait Policy: Send + Sync {
    /// Asked first, once. The other questions are about the same peer.
    fn check(
        &mut self,
        calling_ae: &str,
        called_ae: &str,
    ) -> impl Future<Output = Result<(), Rejection>> + Send;
    /// `sends` when the peer wants to get objects of this class over its own association.
    fn supports(&self, abstract_syntax: &str, sends: bool) -> bool;
    /// Whether we may send it objects of this class then.
    fn sends(&self, abstract_syntax: &str) -> bool;
    fn choose<'p>(&self, abstract_syntax: &str, proposed: &'p [String]) -> Option<&'p str>;
}

pub(crate) struct Association {
    io: Box<dyn Io>,
    inbox: BytesMut,
    outbox: Vec<u8>,
    pending: VecDeque<PDataValue>,
    contexts: Vec<Context>,
    /// SOP classes for which the peer granted us the SCP role. For the acceptor, those for
    /// which the peer has it, so that we may send.
    scp_roles: Vec<String>,
    /// Of a command that has not arrived completely, with its context.
    partial: Option<(u8, Vec<u8>)>,
    requestor: bool,
    peer_ae: String,
    peer_address: Option<SocketAddr>,
    peer_max: u32,
    limits: Limits,
    /// Set while a PDU is partly written: nothing more can be sent.
    broken: bool,
}

impl Association {
    fn new(io: Box<dyn Io>, peer_address: Option<SocketAddr>, mut limits: Limits) -> Self {
        limits.max_pdu = limits.max_pdu.clamp(MIN_PDU, MAX_PDU);
        Self {
            io,
            inbox: BytesMut::new(),
            outbox: Vec::new(),
            pending: VecDeque::new(),
            contexts: Vec::new(),
            scp_roles: Vec::new(),
            partial: None,
            requestor: false,
            peer_ae: String::new(),
            peer_address,
            peer_max: pdu::DEFAULT_MAX_PDU,
            limits,
            broken: false,
        }
    }

    pub fn contexts(&self) -> &[Context] {
        &self.contexts
    }

    pub fn context(&self, id: u8) -> Result<&Context> {
        self.contexts
            .iter()
            .find(|c| c.id == id)
            .ok_or(Error::Protocol(ProtocolError::InvalidPresentationContext))
    }

    pub fn context_for(&self, abstract_syntax: &str) -> Result<Context> {
        self.contexts
            .iter()
            .find(|c| c.abstract_syntax == abstract_syntax)
            .cloned()
            .ok_or(Error::NoAcceptedContext)
    }

    pub fn is_scp_for(&self, sop_class: &str) -> bool {
        self.scp_roles.iter().any(|c| c == sop_class)
    }

    /// Whether objects of this class can be sent: always over an association of our own, and
    /// over that of a peer when it is to receive them.
    pub fn may_send(&self, sop_class: &str) -> bool {
        self.requestor || self.is_scp_for(sop_class)
    }

    pub fn peer_ae(&self) -> &str {
        &self.peer_ae
    }

    pub fn peer_address(&self) -> Option<SocketAddr> {
        self.peer_address
    }

    // ---- negotiation ----

    /// Request an association. `Ok` may come without any accepted context.
    pub async fn request(
        io: Box<dyn Io>,
        peer_address: Option<SocketAddr>,
        proposal: Proposal,
        limits: Limits,
        token: &CancellationToken,
    ) -> Result<Self> {
        uid::check_ae(&proposal.calling_ae)?;
        uid::check_ae(&proposal.called_ae)?;
        if proposal.contexts.is_empty() || proposal.contexts.len() > MAX_CONTEXTS {
            return Err(Error::InvalidArgument(
                "between 1 and 128 presentation contexts are required",
            ));
        }
        let mut this = Self::new(io, peer_address, limits);
        this.requestor = true;
        match this.negotiate_request(proposal, token).await {
            Ok(()) => Ok(this),
            Err(e @ (Error::Rejected(_) | Error::PeerAborted(_))) => {
                this.close().await;
                Err(e)
            }
            Err(e) => {
                this.abort().await;
                Err(e)
            }
        }
    }

    async fn negotiate_request(
        &mut self,
        proposal: Proposal,
        token: &CancellationToken,
    ) -> Result<()> {
        let proposed: Vec<_> = (0u8..)
            .zip(proposal.contexts)
            .map(
                |(i, (abstract_syntax, transfer_syntaxes))| PresentationContextProposed {
                    id: 2 * i + 1,
                    abstract_syntax,
                    transfer_syntaxes,
                },
            )
            .collect();
        let mut user_variables = self.own_user_variables();
        user_variables.extend(proposal.scp_roles.iter().map(|class| {
            UserVariableItem::ScuScpRoleSelectionSubItem(
                class.clone(),
                RequestorRoles {
                    scu: false,
                    scp: true,
                },
            )
        }));
        let rq = Pdu::AssociationRQ(AssociationRQ {
            protocol_version: 1,
            calling_ae_title: proposal.calling_ae,
            called_ae_title: proposal.called_ae.clone(),
            application_context_name: uid::APPLICATION_CONTEXT.into(),
            presentation_contexts: proposed.clone(),
            user_variables,
        });
        let mut limit = self.limits.association;
        let sent = self.send(&rq, Some(token)).await;
        match sent {
            // The peer may have said why before it closed the connection.
            Err(Error::ConnectionClosed) => limit = limit.min(CLOSE_TIMEOUT),
            other => other?,
        }
        let ac = match self.read_pdu(&mut Ctl::abort_on(token), limit).await {
            Err(Error::Timeout(_)) if self.broken => return Err(Error::ConnectionClosed),
            Err(Error::Timeout(_)) => return Err(Error::Timeout(TimeoutKind::Association)),
            other => match other? {
                Pdu::AssociationAC(ac) => ac,
                Pdu::AssociationRJ(rj) => return Err(Error::Rejected(rj.into())),
                Pdu::AbortRQ { source } => return Err(Error::PeerAborted(source.into())),
                _ => return Err(ProtocolError::UnexpectedPdu.into()),
            },
        };
        if ac.protocol_version & 1 == 0 {
            return Err(ProtocolError::UnsupportedProtocolVersion.into());
        }
        for result in ac.presentation_contexts {
            if result.reason != PresentationContextResultReason::Acceptance {
                continue;
            }
            let ts = uid::trim(&result.transfer_syntax);
            let context = proposed
                .iter()
                .find(|p| p.id == result.id && p.transfer_syntaxes.iter().any(|t| t == ts))
                .filter(|_| self.contexts.iter().all(|c| c.id != result.id))
                .ok_or(ProtocolError::InvalidPresentationContext)?;
            self.contexts.push(Context {
                id: result.id,
                abstract_syntax: context.abstract_syntax.clone(),
                transfer_syntax: ts.to_owned(),
            });
        }
        for item in &ac.user_variables {
            if let UserVariableItem::ScuScpRoleSelectionSubItem(class, roles) = item {
                let class = uid::trim(class);
                // Without a matching proposal the default roles stay in force.
                if roles.scp && proposal.scp_roles.iter().any(|c| c == class) {
                    self.scp_roles.push(class.to_owned());
                }
            }
        }
        self.peer_ae = proposal.called_ae;
        self.set_peer_max(&ac.user_variables)
    }

    /// Accept an association, or reject it if `busy` or not allowed. An error
    /// comes with the calling AE title, which is empty if it is not known.
    pub async fn accept(
        io: Box<dyn Io>,
        peer_address: SocketAddr,
        policy: &mut impl Policy,
        busy: bool,
        limits: Limits,
        token: &CancellationToken,
    ) -> Result<Self, (Error, String)> {
        let mut this = Self::new(io, Some(peer_address), limits);
        match this.negotiate_accept(policy, busy, token).await {
            Ok(()) => Ok(this),
            Err(e) => {
                let calling_ae = this.peer_ae.clone();
                match e {
                    Error::Rejected(r) => {
                        let _ = this.send(&Pdu::AssociationRJ(r.into()), None).await;
                        // The requestor closes the connection; wait for that
                        // so that the rejection is not lost in a reset.
                        let _ = timeout(CLOSE_TIMEOUT, this.io.read_u8()).await;
                        this.close().await;
                    }
                    Error::PeerAborted(_) | Error::ConnectionClosed => this.close().await,
                    _ => this.abort().await,
                }
                Err((e, calling_ae))
            }
        }
    }

    async fn negotiate_accept(
        &mut self,
        policy: &mut impl Policy,
        busy: bool,
        token: &CancellationToken,
    ) -> Result<()> {
        let limit = self.limits.association;
        let rq = match self.read_pdu(&mut Ctl::abort_on(token), limit).await {
            Err(Error::Timeout(_)) => return Err(Error::Timeout(TimeoutKind::Association)),
            other => match other? {
                Pdu::AssociationRQ(rq) => rq,
                Pdu::AbortRQ { source } => return Err(Error::PeerAborted(source.into())),
                _ => return Err(ProtocolError::UnexpectedPdu.into()),
            },
        };
        self.peer_ae = uid::trim(&rq.calling_ae_title).to_owned();
        if rq.protocol_version & 1 == 0 {
            return Err(Error::Rejected(Rejection::ProtocolVersionNotSupported));
        }
        if uid::trim(&rq.application_context_name) != uid::APPLICATION_CONTEXT {
            return Err(Error::Rejected(Rejection::ApplicationContextNotSupported));
        }
        policy
            .check(&self.peer_ae, uid::trim(&rq.called_ae_title))
            .await
            .map_err(Error::Rejected)?;
        if busy {
            return Err(Error::Rejected(Rejection::LocalLimitExceeded));
        }
        self.set_peer_max(&rq.user_variables)?;

        let roles: Vec<(&str, &RequestorRoles)> = rq
            .user_variables
            .iter()
            .filter_map(|item| match item {
                UserVariableItem::ScuScpRoleSelectionSubItem(class, roles) if roles.scp => {
                    Some((uid::trim(class), roles))
                }
                _ => None,
            })
            .take(MAX_CONTEXTS)
            .collect();
        let mut user_variables = self.own_user_variables();
        let mut results = Vec::with_capacity(rq.presentation_contexts.len());
        for pc in rq.presentation_contexts {
            if pc.id % 2 == 0
                || results
                    .iter()
                    .any(|r: &PresentationContextResult| r.id == pc.id)
            {
                return Err(ProtocolError::InvalidPresentationContext.into());
            }
            let abstract_syntax = uid::trim(&pc.abstract_syntax);
            let proposed: Vec<String> = pc
                .transfer_syntaxes
                .iter()
                .map(|t| uid::trim(t).to_owned())
                .collect();
            let role = roles.iter().find(|r| r.0 == abstract_syntax);
            let (reason, transfer_syntax) = if !policy.supports(abstract_syntax, role.is_some()) {
                (
                    PresentationContextResultReason::AbstractSyntaxNotSupported,
                    uid::IMPLICIT_VR_LE,
                )
            } else if let Some(ts) = policy.choose(abstract_syntax, &proposed) {
                self.contexts.push(Context {
                    id: pc.id,
                    abstract_syntax: abstract_syntax.to_owned(),
                    transfer_syntax: ts.to_owned(),
                });
                if let Some((class, roles)) = role
                    && policy.sends(class)
                    && !self.is_scp_for(class)
                {
                    self.scp_roles.push((*class).to_owned());
                    let granted = RequestorRoles {
                        scu: roles.scu && policy.supports(class, false),
                        scp: true,
                    };
                    user_variables.push(UserVariableItem::ScuScpRoleSelectionSubItem(
                        (*class).to_owned(),
                        granted,
                    ));
                }
                (PresentationContextResultReason::Acceptance, ts)
            } else {
                (
                    PresentationContextResultReason::TransferSyntaxesNotSupported,
                    uid::IMPLICIT_VR_LE,
                )
            };
            results.push(PresentationContextResult {
                id: pc.id,
                reason,
                transfer_syntax: transfer_syntax.to_owned(),
            });
        }
        let ac = Pdu::AssociationAC(AssociationAC {
            protocol_version: 1,
            calling_ae_title: rq.calling_ae_title,
            called_ae_title: rq.called_ae_title,
            application_context_name: uid::APPLICATION_CONTEXT.into(),
            presentation_contexts: results,
            // A role that is not answered stays the default one.
            user_variables,
        });
        self.send(&ac, Some(token)).await
    }

    fn own_user_variables(&self) -> Vec<UserVariableItem> {
        vec![
            UserVariableItem::MaxLength(self.limits.max_pdu),
            UserVariableItem::ImplementationClassUID(dicom_ul::IMPLEMENTATION_CLASS_UID.into()),
            UserVariableItem::ImplementationVersionName(
                dicom_ul::IMPLEMENTATION_VERSION_NAME.into(),
            ),
        ]
    }

    fn set_peer_max(&mut self, items: &[UserVariableItem]) -> Result<()> {
        let announced = items.iter().find_map(|i| match i {
            UserVariableItem::MaxLength(n) => Some(*n),
            _ => None,
        });
        self.peer_max = match announced {
            None => pdu::DEFAULT_MAX_PDU,
            Some(0) => MAX_SENT_PDU,
            // Smaller values would only produce floods of tiny PDUs.
            Some(n) if n < 128 => return Err(ProtocolError::PeerPduLimitTooSmall.into()),
            Some(n) => n.min(MAX_SENT_PDU),
        };
        Ok(())
    }

    // ---- receiving ----

    /// Read one PDU within `limit`, counted for the whole PDU so that a peer
    /// cannot hold the connection by trickling bytes. Cancel safe.
    async fn read_pdu(&mut self, ctl: &mut Ctl<'_>, limit: Duration) -> Result<Pdu> {
        let limit = Instant::now() + limit;
        loop {
            let until = ctl.deadline.map_or(limit, |d| d.min(limit));
            let max_pdu = self.limits.max_pdu;
            tokio::select! {
                biased;
                () = ctl.token.cancelled(), if ctl.deadline.is_none() => {
                    let Some((context, message_id)) = ctl.cancel_rq else {
                        return Err(Error::Cancelled);
                    };
                    ctl.deadline = Some(Instant::now() + ctl.grace);
                    self.send_command(context, &Command::cancel(message_id)).await?;
                }
                r = timeout_at(until, read_pdu(&mut self.io, &mut self.inbox, max_pdu)) => {
                    return match r {
                        Ok(r) => r,
                        Err(_) if ctl.deadline.is_some() => Err(Error::Cancelled),
                        Err(_) => Err(Error::Timeout(TimeoutKind::Response)),
                    };
                }
            }
        }
    }

    /// The next presentation data value, or `None` for a release request. Cancel safe.
    async fn next_pdv(&mut self, ctl: &mut Ctl<'_>, limit: Duration) -> Result<Option<PDataValue>> {
        loop {
            if let Some(pdv) = self.pending.pop_front() {
                return Ok(Some(pdv));
            }
            match self.read_pdu(ctl, limit).await? {
                Pdu::PData { data } if !data.is_empty() => self.pending.extend(data),
                Pdu::ReleaseRQ => return Ok(None),
                Pdu::AbortRQ { source } => return Err(Error::PeerAborted(source.into())),
                _ => return Err(ProtocolError::UnexpectedPdu.into()),
            }
        }
    }

    /// The next command and its context id, or `None` for a release request.
    pub async fn recv_command(&mut self, ctl: &mut Ctl<'_>) -> Result<Option<(u8, Command)>> {
        self.recv_command_within(ctl, self.limits.read).await
    }

    /// The same with another limit for each PDU. Cancel safe: what has arrived is kept.
    async fn recv_command_within(
        &mut self,
        ctl: &mut Ctl<'_>,
        limit: Duration,
    ) -> Result<Option<(u8, Command)>> {
        loop {
            let Some(pdv) = self.next_pdv(ctl, limit).await? else {
                return match self.partial {
                    None => Ok(None),
                    Some(_) => Err(ProtocolError::UnexpectedPdu.into()),
                };
            };
            let id = pdv.presentation_context_id;
            let (begun, data) = self.partial.get_or_insert((id, Vec::new()));
            if pdv.value_type != PDataValueType::Command || *begun != id {
                return Err(ProtocolError::UnexpectedPdu.into());
            }
            if data.len() + pdv.data.len() > MAX_COMMAND {
                return Err(ProtocolError::MalformedCommand.into());
            }
            data.extend_from_slice(&pdv.data);
            if pdv.is_last {
                let (_, data) = self.partial.take().unwrap_or_default();
                self.context(id)?;
                return Ok(Some((id, Command::decode(&data)?)));
            }
        }
    }

    /// Wait for a C-CANCEL-RQ while a request is being answered, and return the id of the
    /// message that it is about. The peer may be silent for as long as it likes; anything else
    /// than this is an error. Cancel safe.
    pub async fn recv_cancel(&mut self, token: &CancellationToken) -> Result<u16> {
        const SILENT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
        let command = self
            .recv_command_within(&mut Ctl::abort_on(token), SILENT)
            .await?;
        let (_, command) = command.ok_or(ProtocolError::UnexpectedPdu)?;
        command.cancelled_id()
    }

    /// The next command, which must be the response to the given request.
    pub async fn recv_response(
        &mut self,
        ctl: &mut Ctl<'_>,
        request: u16,
        message_id: u16,
    ) -> Result<Command> {
        let (_, rsp) = self
            .recv_command(ctl)
            .await?
            .ok_or(ProtocolError::UnexpectedPdu)?;
        rsp.expect_response(request, message_id)?;
        Ok(rsp)
    }

    /// The next fragment of a data set, and whether it is the last one.
    pub async fn recv_data(&mut self, context: u8, ctl: &mut Ctl<'_>) -> Result<(Vec<u8>, bool)> {
        let limit = self.limits.read;
        match self.next_pdv(ctl, limit).await? {
            Some(pdv)
                if pdv.value_type == PDataValueType::Data
                    && pdv.presentation_context_id == context =>
            {
                Ok((pdv.data, pdv.is_last))
            }
            _ => Err(ProtocolError::UnexpectedPdu.into()),
        }
    }

    /// A whole data set of at most `max` bytes.
    pub async fn recv_dataset(
        &mut self,
        context: u8,
        max: usize,
        ctl: &mut Ctl<'_>,
    ) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            let (data, last) = self.recv_data(context, ctl).await?;
            if out.len() + data.len() > max {
                return Err(Error::DatasetTooLarge);
            }
            out.extend_from_slice(&data);
            if last {
                return Ok(out);
            }
        }
    }

    // ---- sending ----

    async fn send(&mut self, pdu: &Pdu, token: Option<&CancellationToken>) -> Result<()> {
        if self.broken {
            return Err(Error::ConnectionClosed);
        }
        self.outbox.clear();
        // Only text fields can fail to encode.
        pdu::write_pdu(&mut self.outbox, pdu)
            .map_err(|_| Error::InvalidArgument("value cannot be encoded in a PDU"))?;
        self.broken = true;
        let write = async {
            self.io.write_all(&self.outbox).await?;
            self.io.flush().await
        };
        let write = timeout(self.limits.write, write);
        let result = match token {
            None => write.await,
            Some(token) => tokio::select! {
                biased;
                r = write => r,
                () = token.cancelled() => return Err(Error::Cancelled),
            },
        };
        result
            .map_err(|_| Error::Timeout(TimeoutKind::Write))?
            .map_err(Error::from_io)?;
        self.broken = false;
        Ok(())
    }

    /// Largest even fragment which fits in one PDU of the peer.
    fn fragment_size(&self) -> usize {
        ((self.peer_max - pdu::PDV_HEADER_SIZE) & !1) as usize
    }

    async fn send_fragment(
        &mut self,
        context: u8,
        value_type: PDataValueType,
        data: Vec<u8>,
        is_last: bool,
        token: Option<&CancellationToken>,
    ) -> Result<()> {
        let pdu = Pdu::PData {
            data: vec![PDataValue {
                presentation_context_id: context,
                value_type,
                is_last,
                data,
            }],
        };
        self.send(&pdu, token).await
    }

    pub async fn send_command(&mut self, context: u8, command: &Command) -> Result<()> {
        let bytes = command.encode();
        let size = self.fragment_size();
        let count = bytes.len().div_ceil(size);
        for (i, chunk) in bytes.chunks(size).enumerate() {
            self.send_fragment(
                context,
                PDataValueType::Command,
                chunk.to_vec(),
                i + 1 == count,
                None,
            )
            .await?;
        }
        Ok(())
    }

    /// Send a data set of exactly `len` bytes.
    pub async fn send_dataset(
        &mut self,
        context: u8,
        data: &mut (dyn AsyncRead + Unpin + Send),
        len: u64,
        token: Option<&CancellationToken>,
    ) -> Result<()> {
        let size = self.fragment_size() as u64;
        let mut left = len;
        loop {
            if token.is_some_and(CancellationToken::is_cancelled) {
                return Err(Error::Cancelled);
            }
            let mut chunk = vec![0; left.min(size) as usize];
            data.read_exact(&mut chunk).await.map_err(Error::Storage)?;
            left -= chunk.len() as u64;
            self.send_fragment(context, PDataValueType::Data, chunk, left == 0, token)
                .await?;
            if left == 0 {
                return Ok(());
            }
        }
    }

    // ---- closing ----

    /// Release as requestor. The operation is complete, so failures only
    /// matter for the log.
    pub async fn release(mut self) {
        if let Err(e) = self.exchange_release().await {
            tracing::debug!("association was not released cleanly: {e}");
        }
        self.close().await;
    }

    async fn exchange_release(&mut self) -> Result<()> {
        self.send(&Pdu::ReleaseRQ, None).await?;
        let token = CancellationToken::new();
        match self
            .read_pdu(&mut Ctl::abort_on(&token), CLOSE_TIMEOUT)
            .await?
        {
            Pdu::ReleaseRP => Ok(()),
            _ => Err(ProtocolError::UnexpectedPdu.into()),
        }
    }

    /// Answer a release request.
    pub async fn confirm_release(mut self) -> Result<()> {
        let result = self.send(&Pdu::ReleaseRP, None).await;
        self.close().await;
        result
    }

    pub async fn abort(mut self) {
        if !self.broken {
            let pdu = Pdu::AbortRQ {
                source: AbortRQSource::ServiceUser,
            };
            self.limits.write = CLOSE_TIMEOUT;
            let _ = self.send(&pdu, None).await;
        }
        self.close().await;
    }

    async fn close(mut self) {
        let _ = timeout(CLOSE_TIMEOUT, self.io.shutdown()).await;
    }
}

/// Read one PDU. Incoming bytes are kept in `inbox`, so that dropping the
/// future loses nothing. The size is checked before anything is buffered.
async fn read_pdu(io: &mut Box<dyn Io>, inbox: &mut BytesMut, max_pdu: u32) -> Result<Pdu> {
    loop {
        let mut need = pdu::PDU_HEADER_SIZE as usize;
        if let Some((&[kind, _, a, b, c, d], _)) = inbox.split_first_chunk::<6>() {
            let max = match kind {
                0x04 => max_pdu,
                0x01..=0x07 => MAX_CONTROL_PDU,
                _ => return Err(ProtocolError::UnexpectedPdu.into()),
            };
            let len = u32::from_be_bytes([a, b, c, d]);
            if len > max {
                return Err(ProtocolError::PduTooLarge.into());
            }
            need += len as usize;
            if inbox.len() >= need {
                let result = pdu::read_pdu(&inbox[..need], MAX_PDU, true);
                inbox.advance(need);
                return result
                    .ok()
                    .flatten()
                    .ok_or(ProtocolError::MalformedPdu.into());
            }
        }
        inbox.reserve(need - inbox.len());
        if io.read_buf(inbox).await.map_err(Error::from_io)? == 0 {
            return Err(Error::ConnectionClosed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every length within a PDU, and every other byte, at its extremes.
    #[tokio::test]
    async fn damaged_pdus_do_not_panic() {
        let rq = Pdu::AssociationRQ(AssociationRQ {
            protocol_version: 1,
            calling_ae_title: "A".into(),
            called_ae_title: "B".into(),
            application_context_name: uid::APPLICATION_CONTEXT.into(),
            presentation_contexts: vec![PresentationContextProposed {
                id: 1,
                abstract_syntax: "1.2".into(),
                transfer_syntaxes: vec!["1.3".into()],
            }],
            user_variables: vec![
                UserVariableItem::MaxLength(4096),
                UserVariableItem::ScuScpRoleSelectionSubItem(
                    "1.2".into(),
                    RequestorRoles {
                        scu: true,
                        scp: true,
                    },
                ),
                UserVariableItem::SopClassExtendedNegotiationSubItem("1.2".into(), vec![1]),
            ],
        });
        let data = Pdu::PData {
            data: vec![PDataValue {
                presentation_context_id: 1,
                value_type: PDataValueType::Data,
                is_last: true,
                data: vec![0; 10],
            }],
        };
        for pdu in [rq, data] {
            let mut bytes = Vec::new();
            pdu::write_pdu(&mut bytes, &pdu).unwrap();
            for i in 0..bytes.len() {
                for value in [0, 1, 0x7F, 0xFF] {
                    let mut changed = bytes.clone();
                    changed[i] = value;
                    let (mut peer, ours) = tokio::io::duplex(4096);
                    peer.write_all(&changed).await.unwrap();
                    drop(peer);
                    let mut inbox = BytesMut::new();
                    let mut io: Box<dyn Io> = Box::new(ours);
                    let _ = read_pdu(&mut io, &mut inbox, MAX_PDU).await;
                    assert!(inbox.capacity() <= 2 * MAX_PDU as usize);
                }
            }
        }
    }
}
