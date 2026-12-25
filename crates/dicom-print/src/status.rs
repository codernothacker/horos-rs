//! What goes wrong, in words. Nothing here repeats what the printer has written, except its
//! own terms for its state.

use std::fmt;
use viewer_net::{Rejection, Status, TimeoutKind};

/// What was being done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Connect,
    Session,
    Film,
    Image,
    Print,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{0}")]
    Settings(&'static str),
    #[error("The certificate files of the printer cannot be used.")]
    Certificates,
    #[error("Cancelled.")]
    Cancelled,
    #[error("{}", network(.0))]
    Network(#[source] viewer_net::Error),
    #[error("{}", refused(.0, .1))]
    Refused(Step, Status),
    #[error("The printer does not print in colour. Set it to grey, and look at the pages again.")]
    NoColor,
    #[error("The printer does not print in grey. Set it to colour.")]
    NoGrey,
    /// It says so itself, with the term of DICOM.
    #[error("The printer reports a failure{}.", because(.0))]
    PrinterFailed(String),
    #[error("The printer could not print a page that it had accepted{}.", because(.0))]
    JobFailed(String),
    #[error("The printer would use another film than the one in the preview.")]
    OtherFilm,
    #[error("The printer would cut off a part of the page.")]
    Cropped,
    #[error("The printer would change the size of the page, so it would not be in true size.")]
    Resized,
    #[error("The answer of the printer is not complete.")]
    Answer,
    #[error("The page cannot be sent like this.")]
    Page,
    #[error("The connection could not be started: {}", .0.kind())]
    System(#[source] std::io::Error),
}

impl From<viewer_net::Error> for Error {
    fn from(e: viewer_net::Error) -> Self {
        match e {
            viewer_net::Error::Cancelled => Self::Cancelled,
            e => Self::Network(e),
        }
    }
}

/// An error, and what had been done before it.
#[derive(Debug)]
pub struct Failed {
    /// Pages that the printer had accepted. It may print them.
    pub accepted: usize,
    /// The printer was told to print one more, and nobody knows whether it does.
    pub unsure: bool,
    pub error: Error,
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.error)?;
        let n = self.accepted;
        let next = n + 1;
        match (n, self.unsure) {
            (0, false) => write!(f, " No page was printed."),
            (0, true) => write!(f, " Page 1 may be printed or not: look at the printer."),
            (1, false) => write!(
                f,
                " Page 1 was accepted before that and may be printed; no page after it is."
            ),
            (n, false) => write!(
                f,
                " Pages 1 to {n} were accepted before that and may be printed; no page after \
                 them is."
            ),
            (1, true) => write!(
                f,
                " Page 1 was accepted before that. Page 2 may be printed or not: look at the \
                 printer."
            ),
            (n, true) => write!(
                f,
                " Pages 1 to {n} were accepted before that. Page {next} may be printed or not: \
                 look at the printer."
            ),
        }
    }
}

impl std::error::Error for Failed {}

fn network(e: &viewer_net::Error) -> String {
    use viewer_net::Error as E;
    match e {
        E::Connect(_) => "The printer cannot be reached. Check its address and port, and whether \
                          it is switched on."
            .into(),
        E::Tls(_) | E::TlsClosed => "The secure connection to the printer was refused.".into(),
        E::Timeout(TimeoutKind::Connect) => {
            "The printer cannot be reached: nobody answered.".into()
        }
        E::Timeout(_) => "The printer does not answer any more.".into(),
        E::Rejected(Rejection::CalledAeNotRecognized) => {
            "The printer does not know its own AE title as it is set here.".into()
        }
        E::Rejected(Rejection::CallingAeNotRecognized) => {
            "The printer does not know our AE title. It has to be entered there.".into()
        }
        E::Rejected(_) => "The printer refuses the connection for now.".into(),
        E::PeerAborted(_) | E::ConnectionClosed | E::Network(_) => {
            "The connection to the printer was lost.".into()
        }
        E::NoAcceptedContext => "This is no DICOM printer: it does not offer printing.".into(),
        _ => "The printer answered in a way that cannot be understood.".into(),
    }
}

fn refused(step: &Step, status: &Status) -> String {
    let what = match step {
        Step::Connect => "to say how it is",
        Step::Session => "a new job",
        Step::Film => "the film",
        Step::Image => "the page",
        Step::Print => "to print",
    };
    // PS3.4 H.4, and PS3.7 Annex C.
    let why = match status.code() {
        0xC601 | 0xC602 => "its queue is full",
        0xC603 | 0xC613 => "the page has more dots than it can print",
        0xC605 | 0x0213 | 0xA700 => "it has not enough memory for the page",
        0xC600 | 0xC604 => "it has lost the film",
        0x0106 | 0x0116 => "it cannot do one of the settings, for example the film size or medium",
        0x0120 | 0x0121 => "it needs a setting that was not sent",
        0x0124 => "it does not allow us to",
        _ => "it gives no reason that we know",
    };
    format!(
        "The printer refuses {what}: {why} (status {:04X}).",
        status.code()
    )
}

fn because(info: &str) -> String {
    match info {
        "" => String::new(),
        info => format!(": {info}"),
    }
}

/// A term of the printer about its state, like `FILM JAM`, in small letters. Nothing that could
/// be a sentence.
pub(crate) fn term(text: &str) -> String {
    let good = |c: char| c.is_ascii_alphanumeric() || " _-".contains(c);
    let text = text.trim_matches(['\0', ' ']);
    if text.len() > 16 || !text.chars().all(good) || text.eq_ignore_ascii_case("NORMAL") {
        return String::new();
    }
    text.replace('_', " ").to_ascii_lowercase()
}

/// What the user has to know although the pages were accepted.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Note {
    /// It knows no Presentation LUT.
    OwnGreys,
    /// The state of the printer is a warning, with its term.
    Warning(String),
    /// It made the page smaller, or left out dots.
    Resized,
    /// Something of the page was cut off, which it said only afterwards.
    Cropped,
    /// It does another number of copies.
    Copies,
    /// Some settings were not used.
    Settings,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::OwnGreys => {
                "The printer cannot be told how light each grey is meant to be, so it prints with \
                 its own curve. The greys may differ from those on the screen."
            }
            Self::Warning(info) if info.is_empty() => "The printer reports a warning.",
            Self::Warning(info) => return write!(f, "The printer reports a warning: {info}."),
            Self::Resized => {
                "The printer has changed the size of the page or its dots. Nothing on it is in \
                 true size."
            }
            Self::Cropped => "The printer has cut off a part of the page. Look at the film.",
            Self::Copies => "The printer does another number of copies than the one that is set.",
            Self::Settings => {
                "The printer does not use all of the settings, for example the density."
            }
        };
        f.write_str(text)
    }
}
