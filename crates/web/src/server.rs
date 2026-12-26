//! Listens, and keeps the number and the time of connections within limits.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;
use tokio::time::{Sleep, sleep, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use viewer_library::{Library, StudyId, UnixTime};
use viewer_nearby::Announcer;
use viewer_net::{ClientAuth, TlsServer};

use crate::body::{SLOWEST, STALLED};
use crate::certificate::{fingerprint, is_name, own_address};
use crate::error::{Error, Result};
use crate::model::*;
use crate::password::{Stored, check};
use crate::route::{Line, handle};
use crate::site::Site;
use crate::store::{FILE_NAME, Store, lock};
use crate::{rights, upload};

const CONNECTIONS: usize = 128;
/// A browser opens six.
const FROM_ONE: usize = 16;
/// For the headers of a request, and how long an open connection may wait for the next one.
const HEADERS: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });
const HANDSHAKE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// The web server with its settings, accounts and access log. It owns its threads, and
/// listens only while the settings say so.
pub struct WebServer {
    pub(crate) site: Arc<Site>,
    settings: Mutex<WebSettings>,
    wanted: watch::Sender<WebSettings>,
    state: Arc<Mutex<WebState>>,
    announced: Arc<Mutex<Announced>>,
    stop: CancellationToken,
    tasks: TaskTracker,
    runtime: Option<Runtime>,
}

impl WebServer {
    pub const SHUTDOWN_LIMIT: Duration = Duration::from_secs(5);

    /// Whether somebody has used it with this library.
    pub fn is_used(library: &Library) -> bool {
        rights::folder(library.root()).join(FILE_NAME).exists()
    }

    /// Opens or makes `web.sqlite` in a folder of the library that is closed to other users, and
    /// starts what is switched on.
    pub fn open(library: Library) -> Result<Self> {
        let folder = rights::folder(library.root());
        rights::close(&folder)?;
        let store = Store::open(&folder)?;
        let settings = store.settings()?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(32)
            .thread_name("web")
            .enable_all()
            .build()
            .map_err(Error::Start)?;
        let site = Arc::new(Site::new(library, store)?);
        upload::tidy(&site);
        let (wanted, watched) = watch::channel(settings.clone());
        let out = Self {
            site,
            settings: Mutex::new(settings),
            wanted,
            state: Arc::new(Mutex::new(WebState::Off)),
            announced: Arc::default(),
            stop: CancellationToken::new(),
            tasks: TaskTracker::new(),
            runtime: Some(runtime),
        };
        let house = House {
            site: out.site.clone(),
            state: out.state.clone(),
            announced: out.announced.clone(),
            stop: out.stop.clone(),
            tasks: out.tasks.clone(),
            from: Arc::default(),
            all: Arc::default(),
        };
        if let Some(runtime) = &out.runtime {
            out.tasks.spawn_on(house.run(watched), runtime.handle());
        }
        Ok(out)
    }

    /// Ends all connections and waits for the threads. `true` when nothing uses the library
    /// any more.
    pub fn shutdown(mut self) -> bool {
        let start = Instant::now();
        self.stop.cancel();
        self.tasks.close();
        let Some(runtime) = self.runtime.take() else {
            return true;
        };
        let limit = Self::SHUTDOWN_LIMIT - Duration::from_secs(1);
        let ended = runtime.block_on(async { timeout(limit, self.tasks.wait()).await.is_ok() });
        runtime.shutdown_timeout(Self::SHUTDOWN_LIMIT.saturating_sub(start.elapsed()));
        ended && Arc::strong_count(&self.site) == 1
    }

    pub fn events(&self) -> Receiver<WebEvent> {
        let (sender, receiver) = channel();
        self.site.listen(sender);
        receiver
    }

    pub fn settings(&self) -> WebSettings {
        lock(&self.settings).clone()
    }

    /// Checks and stores them. The server follows soon, see [`Self::state`].
    pub fn set_settings(&self, settings: &WebSettings) -> Result<()> {
        let mut settings = settings.clone();
        if settings.port == 0 {
            return Err(Error::Invalid("the port is missing"));
        }
        if settings.names.len() > 20 || settings.names.iter().any(|n| !is_name(n)) {
            return Err(Error::Invalid("this is not the name of a computer"));
        }
        settings.shown_as = settings.shown_as.trim().to_owned();
        if settings.announce {
            if settings.tls.is_none() {
                return Err(Error::Invalid(
                    "a library is only announced with a certificate",
                ));
            }
            if settings.shown_as.is_empty() {
                settings.shown_as = format!("Viewer {}", random()?.to_uppercase());
            }
        }
        if !settings.shown_as.is_empty() && !viewer_nearby::is_label(&settings.shown_as) {
            return Err(Error::Invalid("the name for others is too long"));
        }
        if settings.enabled {
            if self.site.store.accounts()?.is_empty() {
                return Err(Error::Invalid("make an account first"));
            }
            if settings.others && settings.tls.is_none() {
                return Err(Error::Invalid(
                    "other computers can only connect with a certificate",
                ));
            }
            if let Some(tls) = &settings.tls {
                tls_of(tls)?;
            }
        }
        let mut own = lock(&self.settings);
        self.site.store.set_settings(&settings)?;
        *own = settings.clone();
        self.wanted.send_replace(settings);
        Ok(())
    }

    pub fn state(&self) -> WebState {
        lock(&self.state).clone()
    }

    /// Whether other viewers are told of the library.
    pub fn announced(&self) -> Announced {
        *lock(&self.announced)
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        self.site.store.accounts()
    }

    /// Takes a moment, as the password is worked on for long.
    pub fn add_account(&self, config: &AccountConfig, password: &str) -> Result<AccountId> {
        check(&config.name, password)?;
        self.site.store.add_account(config, &Stored::new(password)?)
    }

    /// Whoever is logged in with it has to log in again.
    pub fn update_account(&self, id: AccountId, config: &AccountConfig) -> Result<()> {
        self.site.store.update_account(id, config)?;
        self.site.forget(id);
        Ok(())
    }

    /// As [`Self::update_account`].
    pub fn set_password(&self, id: AccountId, password: &str) -> Result<()> {
        let account = self.site.store.account(id)?;
        let account = account.ok_or(Error::NotFound("account"))?;
        check(&account.name, password)?;
        self.site.store.set_password(id, &Stored::new(password)?)?;
        self.site.forget(id);
        Ok(())
    }

    /// The last account cannot be removed while the server is on.
    pub fn remove_account(&self, id: AccountId) -> Result<()> {
        if self.settings().enabled && self.accounts()?.len() < 2 {
            return Err(Error::Invalid(
                "switch the web server off before removing its last account",
            ));
        }
        self.site.store.remove_account(id)?;
        self.site.forget(id);
        Ok(())
    }

    /// The account may see these studies too, each for itself, with the images that they have
    /// now, and until this moment. It stays logged in. Sharing one again takes in what has come
    /// since.
    pub fn share(&self, id: AccountId, studies: &[StudyId], until: Option<UnixTime>) -> Result<()> {
        if until.is_some_and(|until| self.site.clock() >= until) {
            return Err(Error::Invalid("this day is over"));
        }
        let mut all = Vec::new();
        for study in studies {
            let files = self.site.library.study_files(*study)?.into_iter();
            // What is merged into it has a number of its own.
            let images = files.filter(|f| f.study == *study).map(|f| f.image);
            all.push((*study, images.collect()));
        }
        self.site.store.share(id, &all, until)?;
        self.site.forget_all();
        Ok(())
    }

    /// Takes that back. The study stays in the albums that it is in.
    pub fn unshare(&self, id: AccountId, study: StudyId) -> Result<()> {
        self.site.store.unshare(id, study)?;
        self.site.forget_all();
        Ok(())
    }

    /// The latest first.
    pub fn access(&self, limit: u32) -> Result<Vec<Access>> {
        self.site.store.access(limit)
    }

    /// How many are logged in with a browser.
    pub fn sessions(&self) -> usize {
        lock(&self.site.sessions).count(self.site.now())
    }

    pub fn log_all_out(&self) {
        lock(&self.site.sessions).close_all();
        self.site.forget_all();
    }

    /// Uploads end before less than this is free on the disk.
    #[cfg(test)]
    pub(crate) fn set_reserve(&self, bytes: u64) {
        self.site.reserve.store(bytes, Ordering::SeqCst);
    }

    /// What the server takes for the time.
    #[cfg(test)]
    pub(crate) fn set_clock(&self, now: UnixTime) {
        self.site.fixed.store(now, Ordering::SeqCst);
    }

    /// Closed to other users of the computer. For the key of a certificate.
    pub fn folder(&self) -> PathBuf {
        rights::folder(self.site.root())
    }
}

impl Drop for WebServer {
    /// Without waiting, see [`Self::shutdown`].
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// Eight digits that say nothing.
fn random() -> Result<String> {
    let mut bytes = [0; 4];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn tls_of(tls: &WebTls) -> Result<(TlsServer, String)> {
    let certificate = std::fs::read(&tls.certificate).map_err(|_| Error::Certificate)?;
    let key = std::fs::read(&tls.key).map_err(|_| Error::Certificate)?;
    let server = TlsServer::from_pem(&certificate, &key, ClientAuth::NotRequired);
    let server = server.map_err(|_| Error::Certificate)?;
    Ok((server, fingerprint(&tls.certificate)?))
}

#[derive(Clone)]
struct House {
    site: Arc<Site>,
    state: Arc<Mutex<WebState>>,
    announced: Arc<Mutex<Announced>>,
    stop: CancellationToken,
    tasks: TaskTracker,
    from: Arc<Mutex<HashMap<IpAddr, usize>>>,
    all: Arc<AtomicUsize>,
}

impl House {
    fn set(&self, state: WebState) {
        *lock(&self.state) = state;
        self.site.emit(WebEvent::State);
    }

    async fn run(self, mut wanted: watch::Receiver<WebSettings>) {
        loop {
            let settings = wanted.borrow_and_update().clone();
            // All connections of the settings before end with them.
            let open = self.stop.child_token();
            let _open = open.clone().drop_guard();
            let mut announcer = None;
            if settings.enabled {
                self.set(WebState::Starting);
                if let Ok(mut names) = self.site.names.write() {
                    *names = settings.names.clone();
                }
                match self.bind(&settings).await {
                    Ok((listener, tls)) => {
                        announcer = self.announce(&settings, tls.is_some());
                        self.tasks
                            .spawn(self.clone().accept(listener, tls, open.clone()));
                    }
                    Err(why) => self.set(WebState::Failed(why)),
                }
            } else {
                lock(&self.site.sessions).close_all();
                self.set(WebState::Off);
            }
            let ends = tokio::select! {
                () = self.stop.cancelled() => true,
                changed = wanted.changed() => changed.is_err(),
            };
            // It says goodbye, which takes a moment.
            let _ = tokio::task::spawn_blocking(move || drop(announcer)).await;
            *lock(&self.announced) = Announced::No;
            if ends {
                return;
            }
        }
    }

    fn announce(&self, settings: &WebSettings, tls: bool) -> Option<Announcer> {
        // Without TLS whoever finds it could not check who it is.
        if !settings.announce || !tls {
            return None;
        }
        let own = match settings.others {
            true => viewer_nearby::near(own_address()),
            false => Some(Ipv4Addr::LOCALHOST),
        };
        let made_up = random().map(|r| format!("viewer-{r}"));
        let announcer = own.zip(made_up.ok()).and_then(|(own, made_up)| {
            Announcer::start(own, settings.port, &settings.shown_as, &made_up).ok()
        });
        *lock(&self.announced) = match announcer {
            Some(_) => Announced::Yes,
            None => Announced::Failed,
        };
        self.site.emit(WebEvent::State);
        announcer
    }

    async fn bind(
        &self,
        settings: &WebSettings,
    ) -> Result<(TcpListener, Option<TlsServer>), &'static str> {
        let tls = settings.tls.as_ref().map(tls_of).transpose();
        let tls = tls.map_err(|_| "the certificate or its key cannot be used")?;
        // Whatever is in the file: other computers never without TLS.
        if settings.others && tls.is_none() {
            return Err("other computers can only connect with a certificate");
        }
        let accounts = self.site.store.accounts();
        if accounts.map_or(true, |a| a.is_empty()) {
            return Err("there is no account");
        }
        let address = match settings.others {
            true => Ipv4Addr::UNSPECIFIED,
            false => Ipv4Addr::LOCALHOST,
        };
        let address = SocketAddr::from((address, settings.port));
        // The port of the settings before may still be closing.
        let mut tries = 0;
        let listener = loop {
            match TcpListener::bind(address).await {
                Ok(listener) => break listener,
                Err(_) if tries < 10 => tries += 1,
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                    return Err("another program uses this port");
                }
                Err(_) => return Err("this port cannot be used"),
            }
            sleep(Duration::from_millis(100)).await;
        };
        let (tls, fingerprint) = tls.unzip();
        self.set(WebState::Running {
            address: listener.local_addr().unwrap_or(address),
            others: settings.others,
            fingerprint,
        });
        Ok((listener, tls))
    }

    async fn accept(self, listener: TcpListener, tls: Option<TlsServer>, open: CancellationToken) {
        loop {
            let accepted = tokio::select! {
                () = open.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            let Ok((stream, peer)) = accepted else {
                // Out of handles, for example.
                sleep(Duration::from_millis(100)).await;
                continue;
            };
            let Some(place) = Place::take(&self, peer.ip()) else {
                continue;
            };
            let (house, tls, open) = (self.clone(), tls.clone(), open.clone());
            self.tasks.spawn(async move {
                let _place = place;
                house.serve(stream, peer.ip(), tls, open).await;
            });
        }
    }

    async fn serve(
        self,
        stream: TcpStream,
        from: IpAddr,
        tls: Option<TlsServer>,
        open: CancellationToken,
    ) {
        let Ok(local) = stream.local_addr() else {
            return;
        };
        let _ = stream.set_nodelay(true);
        let line = Line {
            from,
            local: local.ip(),
            port: local.port(),
            tls: tls.is_some(),
        };
        match tls {
            None => self.talk(stream, line, open).await,
            Some(tls) => {
                let accepted = tokio::select! {
                    () = open.cancelled() => return,
                    accepted = tls.accept(stream, HANDSHAKE) => accepted,
                };
                if let Ok(stream) = accepted {
                    self.talk(stream, line, open).await;
                }
            }
        }
    }

    async fn talk(
        self,
        stream: impl AsyncRead + AsyncWrite + Unpin,
        line: Line,
        open: CancellationToken,
    ) {
        let site = self.site.clone();
        let service = service_fn(move |request| {
            let site = site.clone();
            async move { Ok::<_, Infallible>(handle(site, line, request).await) }
        });
        let io = TokioIo::new(Watched {
            stream,
            left: STALLED,
            waiting: None,
        });
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(HEADERS)
            .max_headers(64)
            .max_buf_size(32 * 1024)
            .serve_connection(io, service);
        tokio::select! {
            _ = connection => {}
            () = open.cancelled() => {}
        }
    }
}

/// Counts a connection while it is open.
struct Place(House, IpAddr);

impl Place {
    fn take(house: &House, from: IpAddr) -> Option<Self> {
        let mut all = lock(&house.from);
        let own = all.get(&from).copied().unwrap_or(0);
        if house.all.load(Ordering::SeqCst) >= CONNECTIONS || own >= FROM_ONE {
            return None;
        }
        house.all.fetch_add(1, Ordering::SeqCst);
        all.insert(from, own + 1);
        Some(Self(house.clone(), from))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.all.fetch_sub(1, Ordering::SeqCst);
        let mut all = lock(&self.0.from);
        if let Some(own) = all.get_mut(&self.1) {
            *own -= 1;
            if *own == 0 {
                all.remove(&self.1);
            }
        }
    }
}

/// Fails when the other side takes nothing for a while, or on the whole too little: every wait
/// for it uses up a time, and what it takes gives some of that back.
struct Watched<S> {
    stream: S,
    /// How long it may still let us wait.
    left: Duration,
    waiting: Option<(Instant, Pin<Box<Sleep>>)>,
}

impl<S> Watched<S> {
    fn watch<T>(
        &mut self,
        cx: &mut Context<'_>,
        polled: Poll<io::Result<T>>,
        taken: impl Fn(&T) -> usize,
    ) -> Poll<io::Result<T>> {
        if let Poll::Ready(done) = &polled {
            if let Some((since, _)) = self.waiting.take() {
                self.left = self.left.saturating_sub(since.elapsed());
            }
            let bytes = done.as_ref().map_or(0, taken) as f64;
            let earned = Duration::from_secs_f64(bytes / f64::from(SLOWEST));
            self.left = (self.left + earned).min(STALLED);
            return polled;
        }
        let left = self.left;
        let start = || (Instant::now(), Box::pin(sleep(left)));
        let (_, end) = self.waiting.get_or_insert_with(start);
        match end.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(Err(io::ErrorKind::TimedOut.into())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_read(cx, buffer)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.stream).poll_write(cx, bytes);
        this.watch(cx, polled, |n| *n)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.stream).poll_flush(cx);
        this.watch(cx, polled, |()| 0)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.stream).poll_shutdown(cx);
        this.watch(cx, polled, |()| 0)
    }
}
