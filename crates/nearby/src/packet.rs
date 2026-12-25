//! The few messages of DNS (RFC 1035) that are needed here, as RFC 6762 and RFC 6763 use them.

/// What is searched for, for this program alone.
pub const KIND: [&str; 3] = ["_viewer-library", "_tcp", "local"];
/// No message that is of use here is longer.
pub const LONGEST: usize = 1500;

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;
const ANY: u16 = 255;
/// Internet. The highest bit asks for an answer to the asker alone, or says that a record
/// replaces all that were known before.
const IN: u16 = 1;
const TOP: u16 = 0x8000;
/// Seconds that a record is kept, as RFC 6762 recommends, and the most for a simple asker.
const LONG: u32 = 4500;
const SHORT: u32 = 120;
const LEGACY: u32 = 10;
/// Records and questions of one message.
const MOST: usize = 64;

/// The labels of a name.
type Name = Vec<Vec<u8>>;

struct Reader<'a> {
    all: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let out = self.all.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(out)
    }

    fn u16(&mut self) -> Option<u16> {
        let two = self.bytes(2)?;
        Some(u16::from_be_bytes([two[0], two[1]]))
    }

    /// A name can go on at an earlier place. It has to be earlier each time, so there is an end.
    fn name(&mut self) -> Option<Name> {
        let mut out = Name::new();
        let (mut at, mut before) = (self.at, usize::MAX);
        let (mut jumped, mut length) = (false, 0);
        loop {
            let first = usize::from(*self.all.get(at)?);
            match first {
                0 => {
                    if !jumped {
                        self.at = at + 1;
                    }
                    return Some(out);
                }
                1..=63 => {
                    out.push(self.all.get(at + 1..at + 1 + first)?.to_vec());
                    length += first + 1;
                    at += first + 1;
                    if length > 254 {
                        return None;
                    }
                }
                192.. => {
                    let to = (first & 63) << 8 | usize::from(*self.all.get(at + 1)?);
                    if !jumped {
                        self.at = at + 2;
                    }
                    if to >= before.min(at) {
                        return None;
                    }
                    (at, before, jumped) = (to, to, true);
                }
                _ => return None,
            }
        }
    }
}

fn is(name: &Name, expected: &[&[u8]]) -> bool {
    name.len() == expected.len()
        && name
            .iter()
            .zip(expected)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn kind() -> [&'static [u8]; 3] {
    KIND.map(str::as_bytes)
}

fn put_name(out: &mut Vec<u8>, name: &[&[u8]]) {
    for label in name {
        // All labels are checked where they come in, see `label`.
        out.push(label.len().min(63) as u8);
        out.extend(&label[..label.len().min(63)]);
    }
    out.push(0);
}

/// One message that asks who is there.
pub fn question(id: u16) -> Vec<u8> {
    let mut out = Vec::new();
    for n in [id, 0, 1, 0, 0, 0] {
        out.extend(n.to_be_bytes());
    }
    put_name(&mut out, &kind());
    for n in [PTR, IN | TOP] {
        out.extend(n.to_be_bytes());
    }
    out
}

/// Whether `name` can be shown to others, as one label. All of it has to be seen, in the order
/// in which it is written.
pub fn is_label(name: &str) -> bool {
    (1..=63).contains(&name.len()) && !name.chars().any(is_unseen) && name.trim() == name
}

/// Control characters, blanks other than the usual one, and signs that are not shown or that
/// change the direction of others (Default_Ignorable_Code_Point and Bidi_Control of Unicode).
fn is_unseen(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(
            u32::from(c),
            0xAD | 0x34F
                | 0x61C
                | 0x115F..=0x1160
                | 0x17B4..=0x17B5
                | 0x180B..=0x180F
                | 0x200B..=0x200F
                | 0x2028..=0x202E
                | 0x2060..=0x206F
                // The blank of Braille.
                | 0x2800
                | 0x3164
                | 0xFE00..=0xFE0F
                | 0xFEFF
                | 0xFFA0
                | 0xFFF0..=0xFFFB
                | 0x1BCA0..=0x1BCA3
                | 0x1D173..=0x1D17A
                | 0xE0000..=0xE0FFF
        )
}

/// What is announced.
#[derive(Clone)]
pub struct Service {
    pub name: String,
    /// Of this computer, made up: `<host>.local`.
    pub host: String,
    pub address: [u8; 4],
    pub port: u16,
}

/// How somebody asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asked {
    pub id: u16,
    /// Wants an answer for itself alone.
    pub alone: bool,
}

/// Whether this is a question that the service answers.
pub fn asked(message: &[u8], service: &Service) -> Option<Asked> {
    let mut r = Reader {
        all: message,
        at: 0,
    };
    let (id, flags, questions) = (r.u16()?, r.u16()?, usize::from(r.u16()?));
    r.bytes(6)?;
    // An answer, or something else than a simple question.
    if flags & 0xF800 != 0 || questions > MOST {
        return None;
    }
    let host: [&[u8]; 2] = [service.host.as_bytes(), b"local"];
    let mut found: Option<Asked> = None;
    for _ in 0..questions {
        let (name, of, class) = (r.name()?, r.u16()?, r.u16()?);
        if !matches!(class & !TOP, IN | ANY) {
            continue;
        }
        let ours = match of {
            _ if is(&name, &kind()) => matches!(of, PTR | ANY),
            _ if is(&name, &full(service)) => matches!(of, SRV | TXT | ANY),
            _ if is(&name, &host) => matches!(of, A | ANY),
            _ => false,
        };
        if ours {
            let alone = class & TOP != 0 && found.is_none_or(|f| f.alone);
            found = Some(Asked { id, alone });
        }
    }
    found
}

fn full(service: &Service) -> [&[u8]; 4] {
    let [a, b, c] = kind();
    [service.name.as_bytes(), a, b, c]
}

/// How an answer is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum For {
    Everybody,
    /// A program that knows only simple DNS: it finds its question again in the answer
    /// (RFC 6762, 6.7).
    Simple(u16),
    /// The service ends now.
    Goodbye,
}

/// All that there is to know of the service, in one message.
pub fn answer(service: &Service, to: For) -> Vec<u8> {
    let (id, questions) = match to {
        For::Simple(id) => (id, 1),
        _ => (0, 0),
    };
    let mut out = Vec::new();
    // An answer of somebody who knows it himself.
    for n in [id, 0x8400, questions, 1, 0, 3] {
        out.extend(u16::to_be_bytes(n));
    }
    if questions > 0 {
        put_name(&mut out, &kind());
        out.extend(PTR.to_be_bytes());
        out.extend(IN.to_be_bytes());
    }
    let mut record = |name: &[&[u8]], of: u16, own: bool, time: u32, data: Vec<u8>| {
        let time = match to {
            For::Everybody => time,
            For::Simple(_) => time.min(LEGACY),
            For::Goodbye => 0,
        };
        let class = match own && to == For::Everybody {
            true => IN | TOP,
            false => IN,
        };
        put_name(&mut out, name);
        out.extend(of.to_be_bytes());
        out.extend(class.to_be_bytes());
        out.extend(time.to_be_bytes());
        out.extend((data.len() as u16).to_be_bytes());
        out.extend(data);
    };
    let (full, host) = (full(service), [service.host.as_bytes(), b"local"]);
    let name = |labels: &[&[u8]]| {
        let mut out = Vec::new();
        put_name(&mut out, labels);
        out
    };
    record(&kind(), PTR, false, LONG, name(&full));
    let mut place = vec![0, 0, 0, 0];
    place.extend(service.port.to_be_bytes());
    place.extend(name(&host));
    record(&full, SRV, true, SHORT, place);
    record(&full, TXT, true, LONG, b"\x03v=1".to_vec());
    record(&host, A, true, SHORT, service.address.to_vec());
    out
}

/// A service in a message, without where the message came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub name: String,
    pub port: u16,
    /// `false` when it says goodbye.
    pub there: bool,
}

/// The services of an answer. What is not understood is left out. The address that it names is
/// not looked at: anybody can write anything there.
pub fn told(message: &[u8]) -> Vec<Told> {
    let mut out = Vec::new();
    let _ = read(message, &mut out);
    out
}

fn read(message: &[u8], out: &mut Vec<Told>) -> Option<()> {
    let mut r = Reader {
        all: message,
        at: 0,
    };
    r.u16()?;
    let flags = r.u16()?;
    if flags & 0x8000 == 0 || message.len() > LONGEST {
        return None;
    }
    let mut counts = [0usize; 4];
    for count in &mut counts {
        *count = r.u16()?.into();
    }
    if counts.iter().sum::<usize>() > MOST {
        return None;
    }
    for _ in 0..counts[0] {
        r.name()?;
        r.bytes(4)?;
    }
    let (mut versions, mut places) = (Vec::new(), Vec::new());
    for _ in 0..counts[1..].iter().sum() {
        let (name, of, class) = (r.name()?, r.u16()?, r.u16()?);
        let time = r.bytes(4)?;
        let there = time != [0; 4];
        let length = usize::from(r.u16()?);
        let data = r.bytes(length)?;
        let [instance, rest @ ..] = &name[..] else {
            continue;
        };
        if class & !TOP != IN || !is(&rest.to_vec(), &kind()) {
            continue;
        }
        match of {
            TXT => {
                // Strings with their length before them (RFC 6763, 6).
                let mut left = data;
                while let [n, more @ ..] = left {
                    let n = usize::from(*n);
                    if more.get(..n)? == b"v=1" {
                        versions.push(instance.clone());
                    }
                    left = &more[n..];
                }
            }
            SRV if data.len() > 6 => {
                places.push((
                    instance.clone(),
                    u16::from_be_bytes([data[4], data[5]]),
                    there,
                ));
            }
            _ => {}
        }
    }
    for (instance, port, there) in places {
        let name = String::from_utf8(instance.clone()).ok();
        let name = name.filter(|n| is_label(n) && port != 0 && versions.contains(&instance));
        if let Some(name) = name {
            out.push(Told { name, port, there });
        }
    }
    Some(())
}
