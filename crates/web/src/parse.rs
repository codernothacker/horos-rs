//! Reads what a browser or another program sends, without trusting it. No function here looks
//! at the library, so all of it can be fuzzed.

use std::collections::HashSet;
use std::net::IpAddr;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use hyper::header::{self, HeaderMap, HeaderName};
use hyper::http::uri::Authority;
use hyper::{Method, Uri};
use unicode_normalization::UnicodeNormalization;

/// A request that is not answered, with its status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Refusal(pub u16, pub &'static str);

pub(crate) type Outcome<T> = Result<T, Refusal>;

const LONGEST_TARGET: usize = 4096;
/// Takes DICOM files, and everything else JSON.
pub(crate) const UPLOAD: &str = "/api/upload";

/// Where a request came in.
pub(crate) struct Door<'a> {
    pub tls: bool,
    /// The address of this computer that the other one has connected to.
    pub local: IpAddr,
    pub port: u16,
    pub names: &'a [String],
}

/// The only one with this name.
fn single<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Outcome<Option<&'a str>> {
    let mut all = headers.get_all(name).iter();
    let first = all.next();
    if all.next().is_some() {
        return Err(Refusal(400, "a header is there twice"));
    }
    let text = first.map(|v| v.to_str().map_err(|_| Refusal(400, "a header is not text")));
    text.transpose()
}

/// `name[:port]` of one of our own names. Everything else was led here by the DNS of somebody
/// else ("DNS rebinding"), whose page could then read the answers.
fn is_ours(authority: &str, door: &Door) -> bool {
    let Ok(authority) = authority.parse::<Authority>() else {
        return false;
    };
    if authority.as_str().contains('@') {
        return false;
    }
    let usual = if door.tls { 443 } else { 80 };
    let text = authority.as_str();
    let after = text.rsplit_once(']').map_or(text, |(_, rest)| rest);
    if authority.port_u16().is_none() && after.contains(':') {
        return false;
    }
    if authority.port_u16().unwrap_or(usual) != door.port {
        return false;
    }
    let host = authority.host().to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(address) = bare.parse::<IpAddr>() {
        return address.to_canonical() == door.local.to_canonical();
    }
    let local = door.local.to_canonical().is_loopback() && host == "localhost";
    local || door.names.iter().any(|n| n.eq_ignore_ascii_case(&host))
}

/// What is the same for all requests: method, target, host and where it comes from.
pub(crate) fn admit(method: &Method, uri: &Uri, headers: &HeaderMap, door: &Door) -> Outcome<()> {
    if ![Method::GET, Method::HEAD, Method::POST].contains(method) {
        return Err(Refusal(405, "this method is not offered"));
    }
    if uri.authority().is_some() || !uri.path().starts_with('/') {
        return Err(Refusal(400, "this is not a proxy"));
    }
    if uri.path().len() + uri.query().map_or(0, str::len) > LONGEST_TARGET {
        return Err(Refusal(414, "the address is too long"));
    }
    let host = single(headers, &header::HOST)?.ok_or(Refusal(400, "the host is missing"))?;
    // Some other programs leave the port out. Browsers never do, and it is the name that counts.
    let browser = [&header::ORIGIN, &HeaderName::from_static("sec-fetch-site")];
    let bare = host
        .parse::<Authority>()
        .is_ok_and(|a| a.host() == a.as_str());
    let full = match bare && !browser.iter().any(|b| headers.contains_key(*b)) {
        true => format!("{host}:{}", door.port),
        false => host.to_owned(),
    };
    if !is_ours(&full, door) {
        return Err(Refusal(421, "this computer does not answer for this name"));
    }
    let own = format!("{}://{host}", if door.tls { "https" } else { "http" });
    let origin = single(headers, &header::ORIGIN)?;
    if origin.is_some_and(|o| !o.eq_ignore_ascii_case(&own)) {
        return Err(Refusal(403, "requests from other sites are not answered"));
    }
    let header = |name| single(headers, &HeaderName::from_static(name));
    let site = header("sec-fetch-site")?;
    let foreign = site.is_some_and(|s| !["same-origin", "none"].contains(&s));
    // A link to the first page is no harm: it shows the log-in.
    let link = *method == Method::GET
        && uri.path() == "/"
        && header("sec-fetch-mode")? == Some("navigate")
        && header("sec-fetch-dest")? == Some("document");
    if foreign && !link {
        return Err(Refusal(403, "requests from other sites are not answered"));
    }
    if *method == Method::POST {
        if origin.is_none() {
            return Err(Refusal(403, "the origin is missing"));
        }
        // A form of another site cannot send this type.
        let kind = single(headers, &header::CONTENT_TYPE)?.unwrap_or_default();
        let kind = kind.split(';').next().unwrap_or_default().trim();
        let wanted = match uri.path() == UPLOAD {
            true => "application/dicom",
            false => "application/json",
        };
        if !kind.eq_ignore_ascii_case(wanted) {
            return Err(Refusal(415, "this type is not taken here"));
        }
    }
    Ok(())
}

/// Decoded parts of a path. They are only compared with fixed words and read as numbers or
/// UIDs; none is ever part of a file name.
pub(crate) fn segments(path: &str) -> Outcome<Vec<String>> {
    const WRONG: Refusal = Refusal(400, "the address cannot be read");
    let path = path.strip_prefix('/').ok_or(WRONG)?;
    let mut out = Vec::new();
    for part in path.split('/') {
        if out.len() == 12 {
            return Err(WRONG);
        }
        // `+` is itself in a path, but nothing here has one.
        let mut pairs = form_urlencoded::parse(part.as_bytes());
        let part = match (pairs.next(), pairs.next()) {
            (None, _) => String::new(),
            (Some((name, value)), None) if value.is_empty() => name.into_owned(),
            _ => return Err(WRONG),
        };
        if part.contains(['/', '\\', '\0', '\u{FFFD}']) || part == "." || part == ".." {
            return Err(WRONG);
        }
        out.push(part);
    }
    Ok(out)
}

pub(crate) fn query(uri: &Uri) -> Outcome<Vec<(String, String)>> {
    let pairs = form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes());
    let pairs: Vec<_> = pairs.into_owned().take(65).collect();
    if pairs.len() > 64 {
        return Err(Refusal(400, "there are too many conditions"));
    }
    Ok(pairs)
}

/// PS3.5: numbers with dots between them. Leading zeros are let through, as such files exist.
pub(crate) fn is_uid(text: &str) -> bool {
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    text.len() <= 64 && text.split('.').all(digits)
}

pub(crate) fn uid(text: &str) -> Outcome<&str> {
    match is_uid(text) {
        true => Ok(text),
        false => Err(Refusal(400, "this is not a UID")),
    }
}

pub(crate) fn number<T: std::str::FromStr>(text: &str) -> Outcome<T> {
    let digits = !text.is_empty() && text.len() <= 19 && text.bytes().all(|b| b.is_ascii_digit());
    let number = digits.then(|| text.parse().ok()).flatten();
    number.ok_or(Refusal(400, "this is not a number"))
}

/// The one with this name. Two of them are refused rather than one chosen.
pub(crate) fn cookie(headers: &HeaderMap, wanted: &str) -> Option<String> {
    let all = headers.get_all(header::COOKIE).iter();
    let texts: Vec<&str> = all.filter_map(|v| v.to_str().ok()).collect();
    let mut found = texts.iter().flat_map(|t| t.split(';')).filter_map(|c| {
        let (name, value) = c.trim().split_once('=')?;
        (name == wanted).then_some(value)
    });
    let first = found.next()?;
    let good = first.len() == 64 && first.bytes().all(|b| b.is_ascii_hexdigit());
    (good && found.next().is_none()).then(|| first.to_owned())
}

/// Name and password.
pub(crate) fn basic(headers: &HeaderMap) -> Outcome<Option<(String, String)>> {
    const WRONG: Refusal = Refusal(400, "the log-in cannot be read");
    let Some(text) = single(headers, &header::AUTHORIZATION)? else {
        return Ok(None);
    };
    let (kind, code) = text.split_once(' ').ok_or(WRONG)?;
    if !kind.eq_ignore_ascii_case("basic") || code.len() > 1024 {
        return Err(WRONG);
    }
    let bytes = BASE64_STANDARD.decode(code.trim()).map_err(|_| WRONG)?;
    let text = String::from_utf8(bytes).map_err(|_| WRONG)?;
    let (name, password) = text.split_once(':').ok_or(WRONG)?;
    Ok(Some((name.to_owned(), password.to_owned())))
}

/// One kind of an answer that a client takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Accepted {
    /// `multipart/related` counts as what is in its parts.
    pub multipart: bool,
    pub media: String,
    pub transfer_syntax: Option<String>,
}

/// Best first. Empty when everything is taken.
pub(crate) fn accept(headers: &HeaderMap) -> Outcome<Vec<Accepted>> {
    const WRONG: Refusal = Refusal(400, "the header Accept cannot be read");
    let mut out: Vec<(u32, Accepted)> = Vec::new();
    for value in headers.get_all(header::ACCEPT) {
        let value = value.to_str().map_err(|_| WRONG)?;
        for one in split(value, ',') {
            if out.len() == 32 {
                return Err(WRONG);
            }
            let mut parts = split(&one, ';').into_iter();
            let media = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
            if media.is_empty() {
                continue;
            }
            let (mut of, mut syntax, mut quality) = (None, None, 1000);
            for part in parts {
                let Some((name, value)) = part.split_once('=') else {
                    continue;
                };
                let value = value.trim().trim_matches('"');
                match name.trim().to_ascii_lowercase().as_str() {
                    "type" => of = Some(value.to_ascii_lowercase()),
                    "transfer-syntax" => syntax = Some(value.to_owned()),
                    "q" => {
                        let q: f32 = value.parse().map_err(|_| WRONG)?;
                        quality = (q.clamp(0.0, 1.0) * 1000.0) as u32;
                    }
                    _ => {}
                }
            }
            if syntax.as_deref().is_some_and(|s| s != "*" && !is_uid(s)) {
                return Err(WRONG);
            }
            let multipart = media == "multipart/related";
            let accepted = Accepted {
                multipart,
                media: if multipart {
                    of.unwrap_or_else(|| "*/*".into())
                } else {
                    media
                },
                transfer_syntax: syntax,
            };
            if quality > 0 {
                out.push((quality, accepted));
            }
        }
    }
    out.sort_by_key(|(q, _)| std::cmp::Reverse(*q));
    let out: Vec<Accepted> = out.into_iter().map(|(_, a)| a).collect();
    Ok(out)
}

/// But not within quotes.
fn split(text: &str, at: char) -> Vec<String> {
    let (mut out, mut quoted) = (vec![String::new()], false);
    for c in text.chars() {
        quoted ^= c == '"';
        if c == at && !quoted {
            out.push(String::new());
        } else if let Some(last) = out.last_mut() {
            last.push(c);
        }
    }
    out
}

pub(crate) fn is_date(text: &str) -> bool {
    text.len() == 8
        && text.bytes().all(|b| b.is_ascii_digit())
        && ("01".."13").contains(&&text[4..6])
        && ("01".."32").contains(&&text[6..])
}

/// `A`, `A-`, `-B` or `A-B`, both ends included.
pub(crate) fn dates(text: &str) -> Outcome<(Option<String>, Option<String>)> {
    const WRONG: Refusal = Refusal(400, "this is not a date");
    let end = |t: &str| match t {
        "" => Ok(None),
        t if is_date(t) => Ok(Some(t.to_owned())),
        _ => Err(WRONG),
    };
    let (from, to) = text.split_once('-').unwrap_or((text, text));
    match (end(from)?, end(to)?) {
        (None, None) => Err(WRONG),
        both => Ok(both),
    }
}

/// Numbers from 1 with commas between them.
pub(crate) fn frames(text: &str) -> Outcome<Vec<u32>> {
    const WRONG: Refusal = Refusal(400, "these are not numbers of frames");
    let all: Vec<u32> = text
        .split(',')
        .take(101)
        .map(number)
        .collect::<Outcome<_>>()?;
    let once: HashSet<u32> = all.iter().copied().collect();
    if all.len() > 100 || all.contains(&0) || once.len() != all.len() {
        return Err(WRONG);
    }
    Ok(all)
}

/// Without case, accents and width.
fn plain(text: &str) -> Vec<char> {
    let marks = unicode_normalization::char::is_combining_mark;
    let chars = text.nfkd().filter(|c| !marks(*c));
    chars.flat_map(char::to_lowercase).collect()
}

/// The matching of DICOM (PS3.4 C.2.2.2): `*` is any text and `?` one sign. Case and accents
/// do not matter.
pub(crate) fn matches(pattern: &str, text: &str) -> bool {
    let (p, t) = (plain(pattern.trim()), plain(text.trim()));
    if p.is_empty() {
        return true;
    }
    // Goes back to the last `*` only, so it takes at most the product of the lengths.
    let (mut i, mut j) = (0, 0);
    let mut star = None;
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            (i, j) = (i + 1, j + 1);
        } else if let Some((s, from)) = star {
            star = Some((s, from + 1));
            (i, j) = (s + 1, from + 1);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// The pieces without wildcards, for a search that finds at least all of it.
pub(crate) fn pieces(pattern: &str) -> String {
    let words = pattern.split(['*', '?', '^', '=']);
    words.collect::<Vec<_>>().join(" ")
}

/// Everything above with made-up data.
#[cfg(feature = "fuzzing")]
pub fn fuzz(data: &[u8]) {
    use hyper::header::HeaderValue;
    let mut lines = data.split(|b| *b == b'\n');
    let (Some(method), Some(target)) = (lines.next(), lines.next()) else {
        return;
    };
    let (Ok(method), Ok(uri)) = (Method::from_bytes(method), Uri::try_from(target)) else {
        return;
    };
    let mut headers = HeaderMap::new();
    for line in lines.take(64) {
        let mut parts = line.splitn(2, |b| *b == b':');
        let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name),
            HeaderValue::from_bytes(value.trim_ascii()),
        ) {
            headers.append(name, value);
        }
    }
    let names = ["viewer.example".to_owned()];
    let door = Door {
        tls: data.len() % 2 == 0,
        local: IpAddr::from([127, 0, 0, 1]),
        port: 3333,
        names: &names,
    };
    if admit(&method, &uri, &headers, &door).is_ok() {
        // Whoever gets in has asked for one of our names, and says no other origin.
        let host = headers[header::HOST].to_str().unwrap().to_ascii_lowercase();
        let ours = [
            "127.0.0.1",
            "localhost",
            "viewer.example",
            "[::ffff:127.0.0.1]",
        ];
        assert!(ours.iter().any(|o| host.starts_with(o)) && !host.contains('@'));
        assert!(method != Method::POST || headers.contains_key(header::ORIGIN));
    }
    if let Ok(parts) = segments(uri.path()) {
        for part in &parts {
            assert!(!part.contains(['/', '\\', '\0']) && part != "..");
            let _ = (uid(part), number::<i64>(part), frames(part), dates(part));
        }
    }
    for (name, value) in query(&uri).unwrap_or_default() {
        if value.len() < 256 {
            assert!(matches(&value, &value) || value.contains(['*', '?']));
            matches(&value, &name);
        }
        let _ = (dates(&value), pieces(&value));
    }
    let _ = (
        cookie(&headers, "viewer"),
        basic(&headers),
        accept(&headers),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::HeaderValue;

    fn map(all: &[(&'static str, &str)]) -> HeaderMap {
        let mut out = HeaderMap::new();
        for (name, value) in all {
            let value = HeaderValue::from_str(value).unwrap();
            out.append(HeaderName::from_static(name), value);
        }
        out
    }

    fn door(names: &[String]) -> Door<'_> {
        Door {
            tls: false,
            local: IpAddr::from([127, 0, 0, 1]),
            port: 3333,
            names,
        }
    }

    fn status(method: Method, target: &str, headers: &[(&'static str, &str)]) -> u16 {
        let names = ["viewer.example".to_owned()];
        let uri: Uri = target.parse().unwrap();
        match admit(&method, &uri, &map(headers), &door(&names)) {
            Ok(()) => 200,
            Err(refusal) => refusal.0,
        }
    }

    #[test]
    fn only_our_own_names_are_answered() {
        for good in [
            "127.0.0.1:3333",
            "localhost:3333",
            "LOCALHOST:3333",
            "viewer.example:3333",
            "[::ffff:127.0.0.1]:3333",
        ] {
            assert_eq!(status(Method::GET, "/", &[("host", good)]), 200, "{good}");
        }
        for bad in [
            "evil.example:3333",
            "127.0.0.1.evil.example:3333",
            "localhost.evil.example:3333",
            "evil.example",
            "127.0.0.2",
            "x@127.0.0.1",
            "127.0.0.1:80",
            "127.0.0.1:",
            "127.0.0.1:99999",
            "127.0.0.2:3333",
            "192.0.2.1:3333",
            "[::1]:3333",
            "x@127.0.0.1:3333",
            "127.0.0.1:3333@evil.example",
            "",
            "localhost:3333/",
            "2130706433:3333",
        ] {
            let got = status(Method::GET, "/", &[("host", bad)]);
            assert_eq!(got, 421, "{bad}");
        }
        // Without a port from other programs, but not from a browser.
        let bare = ("host", "127.0.0.1");
        assert_eq!(status(Method::GET, "/", &[bare]), 200);
        for more in [("origin", "http://127.0.0.1"), ("sec-fetch-site", "none")] {
            assert_eq!(status(Method::GET, "/", &[bare, more]), 421, "{more:?}");
        }
        assert_eq!(status(Method::GET, "/", &[]), 400);
        let twice = [("host", "127.0.0.1:3333"), ("host", "evil.example")];
        assert_eq!(status(Method::GET, "/", &twice), 400);
        let absolute = "http://127.0.0.1:3333/";
        let host = [("host", "127.0.0.1:3333")];
        assert_eq!(status(Method::GET, absolute, &host), 400);
        // From another computer "localhost" is somebody else.
        let far = Door {
            local: IpAddr::from([192, 0, 2, 9]),
            ..door(&[])
        };
        assert!(!is_ours("localhost:3333", &far) && is_ours("192.0.2.9:3333", &far));
        assert!(!is_ours("127.0.0.1:3333", &far));
    }

    #[test]
    fn other_sites_get_nothing() {
        let host = ("host", "127.0.0.1:3333");
        let own = ("origin", "http://127.0.0.1:3333");
        let json = ("content-type", "application/json");
        let post = |more: &[(&'static str, &str)]| {
            let all = [&[host][..], more].concat();
            status(Method::POST, "/api/login", &all)
        };
        assert_eq!(post(&[own, json]), 200);
        assert_eq!(post(&[json]), 403);
        for origin in [
            "http://evil.example",
            "null",
            "https://127.0.0.1:3333",
            "http://127.0.0.1:4444",
            "http://localhost:3333",
            "http://127.0.0.1:3333.evil.example",
        ] {
            assert_eq!(post(&[("origin", origin), json]), 403, "{origin}");
        }
        assert_eq!(post(&[own, own, json]), 400);
        assert_eq!(post(&[own, ("content-type", "text/plain")]), 415);
        assert_eq!(post(&[own]), 415);
        for site in ["cross-site", "same-site", "something new"] {
            assert_eq!(post(&[own, json, ("sec-fetch-site", site)]), 403);
            let get = |target: &str, mode, dest| {
                let all = [
                    host,
                    ("sec-fetch-site", site),
                    ("sec-fetch-mode", mode),
                    ("sec-fetch-dest", dest),
                ];
                status(Method::GET, target, &all)
            };
            assert_eq!(get("/", "navigate", "document"), 200);
            assert_eq!(get("/", "navigate", "iframe"), 403);
            assert_eq!(get("/", "no-cors", "image"), 403);
            assert_eq!(get("/api/studies", "navigate", "document"), 403);
        }
        for method in [Method::PUT, Method::DELETE, Method::OPTIONS, Method::TRACE] {
            assert_eq!(status(method, "/", &[host]), 405);
        }
        let long = format!("/{}", "a".repeat(5000));
        assert_eq!(status(Method::GET, &long, &[host]), 414);
    }

    #[test]
    fn paths() {
        let parts = |p: &str| segments(p).ok().map(|s| s.join("|"));
        assert_eq!(parts("/api/studies/12").as_deref(), Some("api|studies|12"));
        assert_eq!(parts("/").as_deref(), Some(""));
        for bad in [
            "/../web.sqlite",
            "/a/%2e%2e/b",
            "/a%2fb",
            "/a%5cb",
            "/a%00",
            "/%ff",
            "/a&b",
            "/a=b",
            "/1/2/3/4/5/6/7/8/9/10/11/12/13",
        ] {
            assert_eq!(parts(bad), None, "{bad}");
        }
    }

    #[test]
    fn values() {
        assert!(is_uid("1.2.840.10008") && !is_uid("1..2") && !is_uid("") && !is_uid("1.a"));
        assert!(!is_uid(&"1".repeat(65)) && !is_uid("1.2 ") && !is_uid("../1"));
        assert_eq!(number::<i64>("12"), Ok(12));
        for bad in ["", "-1", "+1", " 1", "1e3", "99999999999999999999", "９"] {
            assert!(number::<i64>(bad).is_err(), "{bad}");
        }
        assert_eq!(frames("3,1").unwrap(), [3, 1]);
        assert!(frames("0").is_err() && frames("1,1").is_err() && frames("1,").is_err());
        assert!(frames(&vec!["7"; 5000].join(",")).is_err());
        let day = |s: &str| Some(s.to_owned());
        assert_eq!(dates("20240101-"), Ok((day("20240101"), None)));
        assert_eq!(dates("20240101"), Ok((day("20240101"), day("20240101"))));
        assert!(dates("-").is_err() && dates("20241301").is_err() && dates("2024").is_err());
        assert!(dates("2024010\u{e9}").is_err());
    }

    #[test]
    fn secrets_in_headers() {
        let good = "ab".repeat(32);
        let get = |text: &str| cookie(&map(&[("cookie", text)]), "viewer");
        assert_eq!(get(&format!("a=b; viewer={good}; c")), Some(good.clone()));
        assert_eq!(get(&format!("viewer={good}; viewer={good}")), None);
        assert_eq!(get("viewer=short"), None);
        assert_eq!(get(&format!("xviewer={good}")), None);
        let basic = |text: &str| super::basic(&map(&[("authorization", text)]));
        // "doe:a:b"
        let pair = Some(("doe".to_owned(), "a:b".to_owned()));
        assert_eq!(basic("Basic ZG9lOmE6Yg=="), Ok(pair));
        assert_eq!(super::basic(&map(&[])), Ok(None));
        for bad in [
            "Basic",
            "Basic %%%",
            "Bearer ZG9lOmE6Yg==",
            "Basic ZG9l",
            "Basic /w==",
        ] {
            assert!(basic(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn accepted_kinds() {
        let get = |text: &str| accept(&map(&[("accept", text)])).unwrap();
        let all = get(
            "text/html;q=0.1, multipart/related; type=\"application/dicom\"; \
             transfer-syntax=1.2.840.10008.1.2.1, image/png;q=0, */*;q=0.5",
        );
        let short: Vec<_> = all
            .iter()
            .map(|a| (a.multipart, a.media.as_str()))
            .collect();
        assert_eq!(
            short,
            [
                (true, "application/dicom"),
                (false, "*/*"),
                (false, "text/html")
            ]
        );
        assert_eq!(
            all[0].transfer_syntax.as_deref(),
            Some("1.2.840.10008.1.2.1")
        );
        assert!(get("").is_empty());
        assert!(accept(&map(&[("accept", "a/b;q=x")])).is_err());
        assert!(accept(&map(&[("accept", "a/b;transfer-syntax=../x")])).is_err());
        assert!(accept(&map(&[("accept", &"a/b,".repeat(100))])).is_err());
    }

    #[test]
    fn wildcards() {
        for (pattern, text, wanted) in [
            ("doe^jane", "DOE^Jane", true),
            ("doe", "DOE^Jane", false),
            ("doe*", "DOE^Jane", true),
            ("*jane", "DOE^Jane", true),
            ("d?e^*", "DÖE^Jane", true),
            ("d?e", "de", false),
            ("*", "", true),
            ("", "x", true),
            ("a*b*c", "a_b_b_c", true),
            ("a*b*c", "a_c_b", false),
        ] {
            assert_eq!(matches(pattern, text), wanted, "{pattern} {text}");
        }
        // Not exponential.
        let long = "a".repeat(2000);
        assert!(!matches(&format!("{}b", "a*".repeat(200)), &long));
    }
}
