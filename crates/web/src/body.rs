//! Answers: a whole one, or one that comes in pieces from a thread. A client that does not
//! take the pieces, or only slowly, loses the connection, so that nobody can hold the memory
//! and the threads. See `Watched` in `server`.

use std::io::{self, Write};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use hyper::header::{self, HeaderValue};
use hyper::{Response, StatusCode};
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use crate::site::Room;
use tokio::time::timeout;

const PIECE: usize = 64 * 1024;
const WAITING: usize = 4;
/// Longest time without progress while a client takes an answer.
pub(crate) const STALLED: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });
/// Bytes in a second that a client has to take on the whole. Slower than any network that
/// images are sent over, after a minute that everybody has.
pub(crate) const SLOWEST: u32 = if cfg!(test) { 4 << 20 } else { 256 << 10 };

/// Bytes, and the place in memory that they take up until the client has them.
pub(crate) struct Kept {
    pub bytes: Bytes,
    #[expect(dead_code, reason = "given back when this is dropped")]
    pub room: Room,
}

impl<T: Into<Bytes>> From<T> for Kept {
    fn from(bytes: T) -> Self {
        let bytes = bytes.into();
        Self { bytes, room: None }
    }
}

pub(crate) enum Answer {
    Whole(Kept),
    Pieces(mpsc::Receiver<io::Result<Bytes>>),
}

impl Body for Answer {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        match self.get_mut() {
            Self::Whole(kept) if kept.bytes.is_empty() => Poll::Ready(None),
            // In parts, so that this is dropped only when nearly all is on its way.
            Self::Whole(kept) => {
                let part = kept.bytes.len().min(WAITING * PIECE);
                Poll::Ready(Some(Ok(Frame::data(kept.bytes.split_to(part)))))
            }
            Self::Pieces(pieces) => pieces.poll_recv(cx).map(|p| p.map(|p| p.map(Frame::data))),
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, Self::Whole(kept) if kept.bytes.is_empty())
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Whole(kept) => SizeHint::with_exact(kept.bytes.len() as u64),
            Self::Pieces(_) => SizeHint::default(),
        }
    }
}

/// Sends what is written in pieces. For threads that may block.
pub(crate) struct Pipe {
    sender: mpsc::Sender<io::Result<Bytes>>,
    runtime: Handle,
    kept: Vec<u8>,
}

impl Pipe {
    fn send(&mut self, piece: io::Result<Bytes>) -> io::Result<()> {
        let sending = timeout(STALLED, self.sender.send(piece));
        match self.runtime.block_on(sending) {
            Ok(Ok(())) => Ok(()),
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let taken = bytes.len().min(PIECE - self.kept.len());
        self.kept.extend_from_slice(&bytes[..taken]);
        if self.kept.len() == PIECE {
            self.flush()?;
        }
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.kept.is_empty() {
            return Ok(());
        }
        let piece = std::mem::replace(&mut self.kept, Vec::with_capacity(PIECE));
        self.send(Ok(piece.into()))
    }
}

/// An answer that `make` writes on a thread. When it fails the connection is cut, so that
/// nobody takes a part for the whole.
pub(crate) fn pieces(
    make: impl FnOnce(&mut Pipe) -> io::Result<()> + Send + 'static,
    keep: impl Send + 'static,
) -> Answer {
    let (sender, receiver) = mpsc::channel(WAITING);
    let runtime = Handle::current();
    let mut pipe = Pipe {
        sender,
        runtime: runtime.clone(),
        kept: Vec::with_capacity(PIECE),
    };
    runtime.spawn_blocking(move || {
        let _keep = keep;
        let done = make(&mut pipe).and_then(|()| pipe.flush());
        if let Err(e) = done {
            let _ = pipe.send(Err(e.kind().into()));
        }
    });
    Answer::Pieces(receiver)
}

pub(crate) fn whole(kind: &str, bytes: impl Into<Kept>) -> Response<Answer> {
    answer(kind, Answer::Whole(bytes.into()))
}

pub(crate) fn answer(kind: &str, body: Answer) -> Response<Answer> {
    let mut out = Response::new(body);
    let kind = HeaderValue::from_str(kind);
    let kind = kind.unwrap_or(HeaderValue::from_static("application/octet-stream"));
    out.headers_mut().insert(header::CONTENT_TYPE, kind);
    out
}

pub(crate) fn json(value: &impl serde::Serialize) -> Response<Answer> {
    match serde_json::to_vec(value) {
        Ok(bytes) => whole("application/json", bytes),
        Err(_) => refuse(500, "the answer cannot be written"),
    }
}

pub(crate) fn refuse(status: u16, why: &str) -> Response<Answer> {
    let text = serde_json::json!({ "error": why }).to_string();
    let mut out = whole("application/json", text);
    *out.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
    out
}

/// For all answers. Nothing is kept by the browser, nothing from elsewhere is run or loaded,
/// and no other site can show, read or measure anything of it.
pub(crate) fn secure(mut answer: Response<Answer>, tls: bool) -> Response<Answer> {
    const ALL: [(&str, &str); 10] = [
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; \
             connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'; \
             require-trusted-types-for 'script'",
        ),
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-embedder-policy", "require-corp"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), usb=(), payment=()",
        ),
        ("x-robots-tag", "noindex, nofollow"),
    ];
    let headers = answer.headers_mut();
    for (name, value) in ALL {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if tls {
        // Only while the browser is open for long, as the port may be used without TLS later.
        let day = HeaderValue::from_static("max-age=86400");
        headers.insert(header::STRICT_TRANSPORT_SECURITY, day);
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;
    use std::sync::Arc;
    use tokio::sync::Semaphore;

    /// The memory counts until nearly all of it is on its way.
    #[tokio::test]
    async fn an_answer_keeps_its_place_in_memory_until_the_end() {
        let room = Arc::new(Semaphore::new(3));
        let bytes = vec![7; 3 * WAITING * PIECE - 5];
        let mut answer = Answer::Whole(Kept {
            bytes: bytes.clone().into(),
            room: Some([1, 2].map(|n| room.clone().try_acquire_many_owned(n).unwrap())),
        });
        let mut out = Vec::new();
        while let Some(part) = poll_fn(|cx| Pin::new(&mut answer).poll_frame(cx)).await {
            assert_eq!(room.available_permits(), 0);
            out.extend(part.unwrap().into_data().unwrap());
        }
        assert!(answer.is_end_stream() && out == bytes);
        drop(answer);
        assert_eq!(room.available_permits(), 3);
    }
}
