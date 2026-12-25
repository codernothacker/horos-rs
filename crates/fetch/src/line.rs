//! A connection on which nothing waits for ever, and everything can be cancelled.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::Error;

/// Between two looks whether it was cancelled.
pub(crate) const LOOK: Duration = Duration::from_millis(100);

/// Why a read or a write was given up. Travels through rustls inside of an [`io::Error`].
#[derive(Debug, thiserror::Error)]
pub(crate) enum GivenUp {
    #[error("cancelled")]
    Cancelled,
    #[error("too slow")]
    TooSlow,
}

/// The time until which all has to be there, and the wish to stop.
#[derive(Clone, Copy)]
pub(crate) struct Patience<'a> {
    pub cancel: &'a AtomicBool,
    pub until: Instant,
    pub idle: Duration,
    /// Fewer bytes than this in this time are too few.
    pub slow: (Duration, u64),
}

impl Patience<'_> {
    pub fn check(&self) -> Result<(), GivenUp> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(GivenUp::Cancelled);
        }
        if Instant::now() >= self.until {
            return Err(GivenUp::TooSlow);
        }
        Ok(())
    }
}

pub(crate) struct Line<'a> {
    tcp: TcpStream,
    patience: Patience<'a>,
    /// Since when they are counted, and how many came or went.
    counted: (Instant, u64),
}

impl<'a> Line<'a> {
    pub fn new(tcp: TcpStream, patience: Patience<'a>) -> io::Result<Self> {
        tcp.set_nonblocking(false)?;
        tcp.set_read_timeout(Some(LOOK))?;
        tcp.set_write_timeout(Some(LOOK))?;
        Ok(Self {
            tcp,
            patience,
            counted: (Instant::now(), 0),
        })
    }

    fn patiently(
        &mut self,
        mut work: impl FnMut(&mut TcpStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let begun = Instant::now();
        loop {
            self.patience.check().map_err(io::Error::other)?;
            let (time, least) = self.patience.slow;
            if self.counted.0.elapsed() >= time {
                if self.counted.1 < least {
                    return Err(io::Error::other(GivenUp::TooSlow));
                }
                self.counted = (Instant::now(), 0);
            }
            match work(&mut self.tcp) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if begun.elapsed() > self.patience.idle {
                        return Err(io::Error::other(GivenUp::TooSlow));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                done => {
                    self.counted.1 += *done.as_ref().unwrap_or(&0) as u64;
                    return done;
                }
            }
        }
    }
}

impl Read for Line<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.patiently(|tcp| tcp.read(buf))
    }
}

impl Write for Line<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.patiently(|tcp| tcp.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// What went wrong on the line, for a person.
pub(crate) fn why(e: io::Error) -> Error {
    if let Some(inner) = e.get_ref() {
        match inner.downcast_ref::<GivenUp>() {
            Some(GivenUp::Cancelled) => return Error::Cancelled,
            Some(GivenUp::TooSlow) => return Error::TooSlow,
            None => {}
        }
        match inner.downcast_ref::<rustls::Error>() {
            Some(rustls::Error::InvalidCertificate(_)) => return Error::Certificate,
            Some(_) => return Error::Tls,
            None => {}
        }
    }
    Error::CutOff
}
