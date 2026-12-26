//! Keeps the listener in the state that the settings ask for.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::spawn_blocking;
use tokio::time::sleep;
use viewer_net::{Archive, ScpConfig, ScpServer, StorageConfig};

use crate::answer::Answers;
use crate::error::Reason;
use crate::model::{Event, ListenerState, Settings};
use crate::net;
use crate::receive::{Intake, Source};
use crate::service::Shared;

/// Between two attempts to use an address that is not available.
const RETRY: Duration = Duration::from_secs(15);

pub(crate) async fn run(shared: Arc<Shared>, mut settings: watch::Receiver<Settings>) {
    let mut server: Option<ScpServer> = None;
    let mut current: Option<Settings> = None;
    loop {
        let wanted = settings.borrow_and_update().clone();
        let changed = current
            .as_ref()
            .is_none_or(|c| (&c.ae_title, &c.listener) != (&wanted.ae_title, &wanted.listener));
        if changed && let Some(server) = server.take() {
            server.shutdown().await;
        }
        if wanted.listener.runs() && server.is_none() {
            shared.set_listener(ListenerState::Starting);
            shared.set_listener(match start(&shared, &wanted).await {
                Ok(started) => {
                    let address = started.local_addr();
                    server = Some(started);
                    let exposed = wanted.listener.is_exposed();
                    ListenerState::Running { address, exposed }
                }
                Err(reason) => ListenerState::Failed(reason),
            });
        } else if !wanted.listener.runs() {
            shared.set_listener(ListenerState::Off);
        }
        let failed = wanted.listener.runs() && server.is_none();
        current = Some(wanted);
        tokio::select! {
            () = shared.stop.cancelled() => break,
            changed = settings.changed() => if changed.is_err() { break },
            () = sleep(RETRY), if failed => {}
        }
    }
    if let Some(server) = server {
        server.shutdown().await;
    }
    shared.set_listener(ListenerState::Off);
}

async fn start(shared: &Arc<Shared>, settings: &Settings) -> Result<ScpServer, Reason> {
    let listener = &settings.listener;
    let storage = StorageConfig::new(shared.library.incoming_dir());
    let mut config = ScpConfig::new(&settings.ae_title, storage);
    config.bind = SocketAddr::new(listener.address, listener.port);
    config.allowed_calling_aes = listener.allowed_callers.clone();
    config.receives = listener.enabled;
    config.shutdown_grace = Duration::from_secs(3);
    if let Some(tls) = listener.tls.clone() {
        let tls = spawn_blocking(move || net::server_tls(&tls)).await;
        config.tls = Some(tls.map_err(|_| Reason::Internal)??);
    }
    let intake = Intake {
        shared: shared.clone(),
        source: Source::Listener,
    };
    let answers = listener.answers.then(|| -> Arc<dyn Archive> {
        Arc::new(Answers {
            shared: shared.clone(),
            receives: listener.enabled,
        })
    });
    let server = ScpServer::bind_with(config, intake, answers).await;
    server.map_err(|e| match e {
        viewer_net::Error::Network(_) => Reason::CannotListen,
        e => Reason::of(&e),
    })
}

impl Shared {
    fn set_listener(&self, state: ListenerState) {
        let mut current = crate::db::lock(&self.listener);
        if *current != state {
            *current = state;
            drop(current);
            self.emit(Event::Listener(state));
        }
    }
}
