//! Web addresses, as far as they are needed here.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use crate::{Error, Result};

const LONGEST: usize = 8 << 10;

/// Checked, and without a name, a password and a fragment.
#[derive(Clone, PartialEq, Eq)]
pub struct Address {
    pub(crate) secure: bool,
    /// Without the brackets of IPv6.
    pub(crate) host: String,
    pub(crate) port: u16,
    /// With the query, begins with a slash.
    pub(crate) path: String,
}

impl std::fmt::Debug for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Address(..)")
    }
}

impl FromStr for Address {
    type Err = Error;

    /// `https` is meant when nothing is said.
    fn from_str(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() || text.len() > LONGEST || text.chars().any(char::is_control) {
            return Err(Error::Address);
        }
        let cut = text.find(['/', '?', '#']).unwrap_or(text.len());
        let (secure, rest) = match text.split_once("://") {
            Some((scheme, rest)) if scheme.len() < cut => {
                match scheme.to_ascii_lowercase().as_str() {
                    "https" => (true, rest),
                    "http" => (false, rest),
                    _ => return Err(Error::Scheme),
                }
            }
            _ => (true, text),
        };
        let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        if authority.contains('@') {
            return Err(Error::LoginInAddress);
        }
        let default = if secure { 443 } else { 80 };
        let (host, port) = match authority.strip_prefix('[') {
            Some(rest) => {
                let (host, port) = rest.split_once(']').ok_or(Error::Address)?;
                host.parse::<Ipv6Addr>().map_err(|_| Error::Address)?;
                match port.strip_prefix(':') {
                    None if port.is_empty() => (host, ""),
                    Some(port) => (host, port),
                    None => return Err(Error::Address),
                }
            }
            None => {
                let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
                if !host.is_ascii() {
                    return Err(Error::HostLetters);
                }
                let fine = |b: u8| b.is_ascii_alphanumeric() || b"-._".contains(&b);
                if host.is_empty() || host.len() > 253 || !host.bytes().all(fine) {
                    return Err(Error::Address);
                }
                (host, port)
            }
        };
        let port = match port {
            "" => default,
            port if port.bytes().all(|b| b.is_ascii_digit()) => {
                port.parse().map_err(|_| Error::Address)?
            }
            _ => return Err(Error::Address),
        };
        if port == 0 {
            return Err(Error::Address);
        }
        Ok(Self {
            secure,
            host: host.to_ascii_lowercase(),
            port,
            path: path_of(path),
        })
    }
}

/// Everything but the unreserved letters of RFC 3986, 2.3.
fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            true => out.push(b.into()),
            false => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Without the fragment, and with what cannot be in a line of HTTP written as `%20`.
fn path_of(text: &str) -> String {
    let text = text.split('#').next().unwrap_or_default();
    let mut out = String::with_capacity(text.len() + 1);
    if !text.starts_with('/') {
        out.push('/');
    }
    for b in text.bytes() {
        match b {
            b'!'..=b'~' if !b"\"<>\\^`{|}".contains(&b) => out.push(b.into()),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl Address {
    /// Whether what is sent and received is protected.
    pub fn is_secure(&self) -> bool {
        self.secure
    }

    /// For the question to the person who typed it. Not for a log.
    pub fn server(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Something below this address, as the resources of a service. Each step and each value
    /// is one, whatever is in it. What the address asks already stays.
    pub fn below(&self, steps: &[&str], asks: &[(&str, &str)]) -> Result<Self> {
        let (path, asked) = self.path.split_once('?').unwrap_or((&self.path, ""));
        let mut path = match steps {
            [] => path.to_owned(),
            _ => path.trim_end_matches('/').to_owned(),
        };
        for step in steps {
            // Encoded points would still be read as those that lead upwards.
            if matches!(*step, "" | "." | "..") {
                return Err(Error::Address);
            }
            path += &format!("/{}", encoded(step));
        }
        let mut before = if asked.is_empty() { '?' } else { '&' };
        if !asked.is_empty() {
            path += &format!("?{asked}");
        }
        for (name, value) in asks {
            path += &format!("{before}{}={}", encoded(name), encoded(value));
            before = '&';
        }
        match path.len() > LONGEST {
            true => Err(Error::Address),
            false => Ok(Self {
                path,
                ..self.clone()
            }),
        }
    }

    /// As it can be written down and read again.
    pub fn text(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        format!("{scheme}://{}{}", self.authority(), self.path)
    }

    pub(crate) fn authority(&self) -> String {
        let host = match self.host.contains(':') {
            true => format!("[{}]", self.host),
            false => self.host.clone(),
        };
        match (self.secure, self.port) {
            (true, 443) | (false, 80) => host,
            (_, port) => format!("{host}:{port}"),
        }
    }

    /// The server is this computer: nothing that is sent to it leaves it.
    pub fn is_here(&self) -> bool {
        let ip: Option<IpAddr> = self.host.parse().ok();
        self.host == "localhost" || ip.is_some_and(|ip| ip.is_loopback())
    }

    pub(crate) fn same_server(&self, other: &Self) -> bool {
        (self.secure, &self.host, self.port) == (other.secure, &other.host, other.port)
    }

    /// Where a `Location` leads from here, after RFC 3986, 5.2.
    pub(crate) fn join(&self, to: &str) -> Result<Self> {
        let to = to.trim();
        let scheme = if self.secure { "https" } else { "http" };
        let end = to.find(['/', '?', '#']).unwrap_or(to.len());
        if to[..end].contains(':') {
            // Only addresses that say their scheme in full.
            return match to.contains("://") {
                true => to.parse(),
                false => Err(Error::Scheme),
            };
        }
        if to.starts_with("//") {
            return format!("{scheme}:{to}").parse();
        }
        let own = self.path.split('?').next().unwrap_or("/");
        let path = match to.bytes().next() {
            None | Some(b'#') => self.path.clone(),
            Some(b'/') => without_dots(to),
            Some(b'?') => format!("{own}{to}"),
            Some(_) => {
                let folder = own.rfind('/').map_or("/", |i| &own[..=i]);
                without_dots(&format!("{folder}{to}"))
            }
        };
        if path.len() > LONGEST || path.chars().any(char::is_control) {
            return Err(Error::Address);
        }
        Ok(Self {
            path: path_of(&path),
            ..self.clone()
        })
    }
}

fn without_dots(path: &str) -> String {
    let end = path.find(['?', '#']).unwrap_or(path.len());
    let (path, rest) = path.split_at(end);
    let mut out: Vec<&str> = Vec::new();
    let mut parts = path.split('/').skip(1).peekable();
    while let Some(part) = parts.next() {
        let last = parts.peek().is_none();
        match part {
            "." => {}
            ".." => {
                out.pop();
            }
            part => out.push(part),
        }
        if last && matches!(part, "." | "..") {
            out.push("");
        }
    }
    format!("/{}{rest}", out.join("/"))
}

/// Whether a computer on the internet can have this address. Everything else is this computer,
/// its own network, or not an address of one computer at all.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public4(ip),
        IpAddr::V6(ip) => public6(ip),
    }
}

fn public4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        // Carriers, protocol assignments and benchmarks.
        || (a == 100 && b & 0xC0 == 64)
        || (a, b, c) == (192, 0, 0)
        || (a == 198 && b & 0xFE == 18))
}

fn public6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let v4 = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        public4(Ipv4Addr::new(a, b, c, d))
    };
    match s {
        // An address of IPv4 in another form: mapped, and through a translator (NAT64, 6to4).
        [0, 0, 0, 0, 0, 0xFFFF, h, l] | [0x64, 0xFF9B, 0, 0, 0, 0, h, l] => v4(h, l),
        [0x2002, h, l, ..] => v4(h, l),
        // Teredo and other protocols, documentation.
        [0x2001, 0..=0x1FF, ..] | [0x2001, 0xDB8, ..] => false,
        // All that has been given to the internet so far.
        [first, ..] => first & 0xE000 == 0x2000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_this_computer() {
        let here = |text: &str| text.parse::<Address>().unwrap().is_here();
        for text in [
            "http://127.0.0.1/",
            "http://LocalHost:8042/x",
            "http://[::1]:1/",
        ] {
            assert!(here(text), "{text}");
        }
        for text in [
            "http://127.0.0.1.example/",
            "http://localhost.example/",
            "http://192.168.0.1/",
            "http://0.0.0.0/",
            "http://[::2]/",
        ] {
            assert!(!here(text), "{text}");
        }
    }

    fn parts(text: &str) -> (bool, String, u16, String) {
        let a: Address = text.parse().unwrap();
        (a.secure, a.host, a.port, a.path)
    }

    #[test]
    fn addresses() {
        let of = |s, h: &str, p, path: &str| (s, h.to_owned(), p, path.to_owned());
        for (text, expected) in [
            (
                "https://Pacs.Example/a?b=c#d",
                of(true, "pacs.example", 443, "/a?b=c"),
            ),
            ("pacs:8443/a", of(true, "pacs", 8443, "/a")),
            (" http://10.0.0.1 ", of(false, "10.0.0.1", 80, "/")),
            ("HTTP://[::1]:8042/x", of(false, "::1", 8042, "/x")),
            ("https://h?u=https://x", of(true, "h", 443, "/?u=https://x")),
            ("h/?u=http://x", of(true, "h", 443, "/?u=http://x")),
            ("h/a b\u{fc}\"", of(true, "h", 443, "/a%20b%C3%BC%22")),
            ("h/%20", of(true, "h", 443, "/%20")),
        ] {
            assert_eq!(parts(text), expected, "{text}");
        }
        for text in [
            "",
            "https://",
            "https:///a",
            "file:///etc/passwd",
            "ftp://h/a",
            "https://user:secret@h/",
            "https://h:99999/",
            "https://h:0/",
            "https://h:+80/",
            "https://a b/",
            "https://h\\@x/",
            "https://[::1/",
            "https://[h]/",
            "https://[::1]x/",
            "https://b\u{fc}cher.example/",
            "https://h/a\r\nX: y",
        ] {
            let error = text.parse::<Address>().unwrap_err();
            assert!(!format!("{error} {error:?}").contains("secret"), "{text}");
        }
    }

    /// The examples of RFC 3986, 5.4, but for those with other schemes and parameters.
    #[test]
    fn joined() {
        let base: Address = "http://a/b/c/d;p?q".parse().unwrap();
        for (to, expected) in [
            ("g", "/b/c/g"),
            ("./g", "/b/c/g"),
            ("g/", "/b/c/g/"),
            ("/g", "/g"),
            ("?y", "/b/c/d;p?y"),
            ("g?y", "/b/c/g?y"),
            ("#s", "/b/c/d;p?q"),
            ("g#s", "/b/c/g"),
            ("", "/b/c/d;p?q"),
            (".", "/b/c/"),
            ("./", "/b/c/"),
            ("..", "/b/"),
            ("../g", "/b/g"),
            ("../..", "/"),
            ("../../../g", "/g"),
            ("/./g", "/g"),
            ("/../g", "/g"),
            ("g.", "/b/c/g."),
            ("./g/.", "/b/c/g/"),
            ("g/../h", "/b/c/h"),
            ("g?y/../x", "/b/c/g?y/../x"),
        ] {
            assert_eq!(base.join(to).unwrap().path, expected, "{to}");
        }
        let other = base.join("//g:81/x").unwrap();
        assert_eq!(
            (other.secure, other.host.as_str(), other.port),
            (false, "g", 81)
        );
        assert!(base.join("https://g").unwrap().secure);
        for to in ["mailto:a", "file:///a", "https://u@h", "a\r\nb"] {
            assert!(base.join(to).is_err(), "{to}");
        }
    }

    #[test]
    fn below() {
        let of = |text: &str| text.parse::<Address>().unwrap();
        let base = of("https://h:8443/dicom-web/");
        let made = base.below(
            &["studies", "1.2"],
            &[("limit", "5"), ("00100010", "a&b=\u{fc}*")],
        );
        let made = made.unwrap();
        assert_eq!(
            made.text(),
            "https://h:8443/dicom-web/studies/1.2?limit=5&00100010=a%26b%3D%C3%BC%2A"
        );
        assert!(of(&made.text()) == made);
        let one = base.below(&["a/../b?c#d"], &[]).unwrap();
        assert_eq!(one.path, "/dicom-web/a%2F..%2Fb%3Fc%23d");
        assert!(base.below(&[".."], &[]).is_err());
        let wado = of("http://[::1]/wado?x=1").below(&[], &[("a", "b")]);
        assert_eq!(wado.unwrap().text(), "http://[::1]/wado?x=1&a=b");
        let plain = of("h/wado").below(&[], &[("a", "b")]).unwrap();
        assert_eq!(plain.text(), "https://h/wado?a=b");
        assert!(base.below(&[&"x".repeat(9000)], &[]).is_err());
    }

    #[test]
    fn public_and_private() {
        for (ip, public) in [
            ("8.8.8.8", true),
            ("172.32.0.1", true),
            ("100.128.0.1", true),
            ("2606:4700::1", true),
            ("::ffff:8.8.8.8", true),
            ("127.0.0.1", false),
            ("10.1.2.3", false),
            ("172.31.0.1", false),
            ("192.168.0.1", false),
            ("169.254.169.254", false),
            ("100.64.0.1", false),
            ("0.0.0.0", false),
            ("198.19.0.1", false),
            ("224.0.0.1", false),
            ("255.255.255.255", false),
            ("::1", false),
            ("::", false),
            ("fe80::1", false),
            ("fec0::1", false),
            ("fd00::1", false),
            ("ff02::1", false),
            ("::ffff:127.0.0.1", false),
            ("::127.0.0.1", false),
            ("64:ff9b::a00:1", false),
            ("2002:7f00:1::", false),
            ("2001:0:1::", false),
            ("2001:db8::1", false),
        ] {
            assert_eq!(is_public(ip.parse().unwrap()), public, "{ip}");
        }
    }
}
