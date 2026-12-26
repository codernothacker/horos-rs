//! Writes the access log. One thread does it, however many ask at the same time, and nobody
//! without an account can make it write much.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use viewer_library::StudyId;

use crate::error::{Error, Result};
use crate::model::{Action, WebEvent};
use crate::site::Listeners;
use crate::store::{Store, lock};

/// Lines that wait. Then whoever asks waits as well.
const QUEUE: usize = 256;
/// How long somebody waits for a place among them. After that the disk is at fault, and the log
/// must not stop the work.
const PATIENCE: Duration = Duration::from_secs(5);
/// Log-ins that were held up are counted, and written this often.
const HELD: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5000 });
/// Addresses that are counted for themselves, each time.
const ADDRESSES: usize = 16;

pub(crate) struct Line {
    pub account: Option<String>,
    pub from: IpAddr,
    pub action: Action,
    pub study: Option<StudyId>,
}

type Held = Arc<Mutex<HashMap<IpAddr, u32>>>;

pub(crate) struct Journal {
    queue: Option<SyncSender<Line>>,
    held: Held,
    writer: Option<JoinHandle<()>>,
}

impl Journal {
    pub fn start(store: Arc<Store>, listeners: Arc<Listeners>) -> Result<Self> {
        let (queue, lines) = sync_channel(QUEUE);
        let held = Held::default();
        let own = held.clone();
        let writer = std::thread::Builder::new().name("web-log".into());
        let writer = writer.spawn(move || write(&store, &listeners, &lines, &own));
        Ok(Self {
            queue: Some(queue),
            held,
            writer: Some(writer.map_err(Error::Start)?),
        })
    }

    pub async fn add(&self, mut line: Line) {
        let Some(queue) = &self.queue else {
            return;
        };
        let since = Instant::now();
        while let Err(TrySendError::Full(back)) = queue.try_send(line) {
            if since.elapsed() > PATIENCE {
                return tracing::warn!("a line of the access log was lost");
            }
            line = back;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// As [`Self::add`], for threads.
    pub fn add_here(&self, mut line: Line) {
        let Some(queue) = &self.queue else {
            return;
        };
        let since = Instant::now();
        while let Err(TrySendError::Full(back)) = queue.try_send(line) {
            if since.elapsed() > PATIENCE {
                return tracing::warn!("a line of the access log was lost");
            }
            line = back;
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Costs nothing but a number, as anybody can cause it as often as they like.
    pub fn held(&self, from: IpAddr) {
        let mut held = lock(&self.held);
        let whose = match held.len() < ADDRESSES || held.contains_key(&from) {
            true => from,
            // All others together.
            false => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        };
        let count = held.entry(whose).or_default();
        *count = count.saturating_add(1);
    }
}

impl Drop for Journal {
    /// What waits is still written.
    fn drop(&mut self) {
        self.queue = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn write(store: &Store, listeners: &Listeners, lines: &Receiver<Line>, held: &Held) {
    let put = |line: &Line, count| {
        let from = line.from.to_canonical().to_string();
        let account = line.account.as_deref();
        if let Err(e) = store.log(account, &from, line.action, line.study, count) {
            tracing::warn!("could not write the access log: {e}");
        }
    };
    let mut next = Instant::now() + HELD;
    loop {
        let first = lines.recv_timeout(next.saturating_duration_since(Instant::now()));
        let over = matches!(first, Err(RecvTimeoutError::Disconnected));
        let mut some = false;
        for line in first.into_iter().chain(lines.try_iter()).take(QUEUE) {
            put(&line, 1);
            some = true;
        }
        if over || Instant::now() >= next {
            let counted = std::mem::take(&mut *lock(held));
            for (from, count) in counted {
                let line = Line {
                    account: None,
                    from,
                    action: Action::LogInHeld,
                    study: None,
                };
                put(&line, count);
                some = true;
            }
            next = Instant::now() + HELD;
        }
        if some {
            listeners.emit(WebEvent::Access);
        }
        if over {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fifty thousand attempts are a few lines, and what an account does is not lost.
    #[tokio::test]
    async fn attempts_that_are_held_up_are_counted_and_not_written_one_by_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path()).unwrap());
        let journal = Journal::start(store.clone(), Arc::default()).unwrap();
        let attempts = 50_000u32;
        for n in 0..attempts {
            journal.held(IpAddr::V4(Ipv4Addr::from(0x0A00_0000 + n % 1000)));
        }
        assert!(lock(&journal.held).len() <= ADDRESSES + 1);
        for n in 0..1000 {
            let line = Line {
                account: Some("a".into()),
                from: IpAddr::V4(Ipv4Addr::LOCALHOST),
                action: Action::View,
                study: Some(StudyId(n)),
            };
            journal.add(line).await;
        }
        drop(journal);
        let all = store.access(10_000).unwrap();
        let held = all.iter().filter(|a| a.action == Action::LogInHeld);
        let held: Vec<u32> = held.map(|a| a.count).collect();
        assert_eq!(held.iter().sum::<u32>(), attempts);
        assert!(held.len() < 400);
        assert_eq!(
            all.iter().filter(|a| a.action == Action::View).count(),
            1000
        );
    }
}
