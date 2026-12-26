//! From a request to its answer.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body::Body;
use hyper::body::Incoming;
use hyper::header::{self, HeaderValue};
use hyper::http::request::Parts;
use hyper::{Method, Request, Response};
use serde::Deserialize;
use tokio::time::timeout;

use crate::body::{Answer, json, refuse, secure, whole};
use crate::model::{Account, Action};
use crate::parse::{self, Door, Outcome, Refusal, admit, cookie, segments};
use crate::site::{FAILED, HIDDEN, NOT_THERE, Site};
use crate::store::lock;
use crate::{api, dicomweb, upload};

/// The largest thing that anybody may send, but for the files of `upload`.
const BODY: usize = 4096;
const BODY_TIME: Duration = Duration::from_secs(10);
/// Every request of a session has it, see `session`.
const PROOF: &str = "x-viewer-proof";

/// Where a connection comes from, and where it came in.
#[derive(Clone, Copy)]
pub(crate) struct Line {
    pub from: IpAddr,
    pub local: IpAddr,
    pub port: u16,
    pub tls: bool,
}

/// A request that may be answered, with what is needed for it.
pub(crate) struct Asked {
    pub site: Arc<Site>,
    pub parts: Parts,
    pub path: Vec<String>,
    pub line: Line,
}

impl Asked {
    /// Of this server, as the client calls it. The host was checked.
    pub fn base(&self) -> String {
        let host = self.parts.headers.get(header::HOST);
        let host = host.and_then(|h| h.to_str().ok()).unwrap_or_default();
        format!("{}://{host}", if self.line.tls { "https" } else { "http" })
    }

    pub fn cookie(&self) -> Option<String> {
        cookie(&self.parts.headers, cookie_name(self.line.tls))
    }

    /// The account of a session. The cookie alone is not enough.
    pub async fn session(&self) -> Option<Account> {
        let cookie = self.cookie()?;
        let proof = self.parts.headers.get(PROOF)?.to_str().ok()?;
        let now = self.site.now();
        let id = lock(&self.site.sessions).account(&cookie, proof, now)?;
        self.site.account(id).await
    }

    /// Seconds without a request after which a page ends its session, and until it ends anyway.
    pub fn ends(&self, cookie: &str) -> [u64; 2] {
        let left = lock(&self.site.sessions).left(cookie, self.site.now());
        [crate::session::IDLE.as_secs(), left.as_secs()]
    }

    pub async fn log(
        &self,
        account: &Account,
        action: Action,
        study: Option<viewer_library::StudyId>,
    ) {
        let from = self.line.from;
        let name = Some(account.name.as_str());
        self.site.log(name, from, action, study).await;
    }

    /// Writes down what the account may not have. The answer does not tell that it exists.
    async fn noted<T>(&self, account: &Account, answer: Outcome<T>) -> Outcome<T> {
        let refused = answer.as_ref().err();
        if refused.is_some_and(|r| *r == HIDDEN || r.0 == 403) {
            let path = self.path.clone();
            let query = parse::query(&self.parts.uri).unwrap_or_default();
            let named = self.site.on_thread(move |s| Ok(s.named(&path, &query)));
            let study = named.await.ok().flatten();
            self.log(account, Action::Refused, study).await;
        }
        answer
    }
}

fn cookie_name(tls: bool) -> &'static str {
    // With this prefix a browser takes it from us alone, and only over TLS.
    if tls { "__Host-viewer" } else { "viewer" }
}

fn cookie_header(tls: bool, value: &str, age: u64) -> HeaderValue {
    let name = cookie_name(tls);
    // Browsers count 127.0.0.1 as safe, so `Secure` works there without TLS too.
    let text = format!("{name}={value}; Path=/; Max-Age={age}; HttpOnly; Secure; SameSite=Strict");
    HeaderValue::from_str(&text).unwrap_or(HeaderValue::from_static(""))
}

pub(crate) async fn handle(
    site: Arc<Site>,
    line: Line,
    request: Request<Incoming>,
) -> Response<Answer> {
    let (parts, body) = request.into_parts();
    let names = site.names.read().map(|n| n.clone()).unwrap_or_default();
    let door = Door {
        tls: line.tls,
        local: line.local,
        port: line.port,
        names: &names,
    };
    let admitted = admit(&parts.method, &parts.uri, &parts.headers, &door);
    // Compressing must not move a file between two steps of the answer.
    let _held = site.library.hold_files();
    let answer = match admitted.and_then(|()| segments(parts.uri.path())) {
        Err(refusal) => Err(refusal),
        Ok(path) => {
            let asked = Asked {
                site,
                parts,
                path,
                line,
            };
            answer(&asked, body).await
        }
    };
    let answer = answer.unwrap_or_else(|refusal| {
        let Refusal(status, why) = match refusal {
            HIDDEN => NOT_THERE,
            other => other,
        };
        refuse(status, why)
    });
    secure(answer, line.tls)
}

async fn answer(asked: &Asked, body: Incoming) -> Outcome<Response<Answer>> {
    let path: Vec<&str> = asked.path.iter().map(String::as_str).collect();
    let post = asked.parts.method == Method::POST;
    match (path.as_slice(), post) {
        ([""], false) => Ok(whole(
            "text/html; charset=utf-8",
            include_str!("pages/index.html"),
        )),
        (["app.js"], false) => Ok(whole(
            "text/javascript; charset=utf-8",
            include_str!("pages/app.js"),
        )),
        (["style.css"], false) => Ok(whole(
            "text/css; charset=utf-8",
            include_str!("pages/style.css"),
        )),
        (["icon.svg"], false) => Ok(whole("image/svg+xml", include_str!("pages/icon.svg"))),
        (["api", "login"], true) => log_in(asked, body).await,
        // The ticket stands for the header, which a browser does not send for a download.
        (["api", "download", ticket], false) => {
            let cookie = asked.cookie().ok_or(NOT_THERE)?;
            let now = asked.site.now();
            let taken = lock(&asked.site.sessions).take_ticket(&cookie, ticket, now);
            let (account, study) = taken.ok_or(NOT_THERE)?;
            let account = asked.site.account(account).await.ok_or(NOT_THERE)?;
            let made = api::download(asked, account.clone(), study).await;
            asked.noted(&account, made).await
        }
        (["api", rest @ ..], post) => {
            let account = asked.session().await;
            let account = account.ok_or(Refusal(401, "please log in"))?;
            match (rest, post) {
                (["logout"], true) => {
                    lock(&asked.site.sessions).close(&asked.cookie().unwrap_or_default());
                    asked.log(&account, Action::LogOut, None).await;
                    let mut out = json(&serde_json::json!({}));
                    let gone = cookie_header(asked.line.tls, "", 0);
                    out.headers_mut().insert(header::SET_COOKIE, gone);
                    Ok(out)
                }
                (["studies", study, "ticket"], true) => {
                    let study: i64 = parse::number(study)?;
                    let own = account.clone();
                    let allowed = move |site: &Site| match own.files {
                        true => site.study(&own, study).map(|s| s.row.id),
                        false => Err(Refusal(403, "this account cannot take files")),
                    };
                    let allowed = asked.site.on_thread(allowed).await;
                    asked.noted(&account, allowed).await?;
                    let cookie = asked.cookie().ok_or(FAILED)?;
                    let now = asked.site.now();
                    let ticket = lock(&asked.site.sessions).ticket(&cookie, study, now);
                    let ticket = ticket.map_err(|_| FAILED)?.ok_or(crate::site::BUSY)?;
                    Ok(json(&serde_json::json!({ "ticket": ticket })))
                }
                (["upload"], true) => {
                    let taken = upload::take(asked, &account, body).await;
                    asked.noted(&account, taken).await
                }
                (rest, false) => {
                    let made = api::answer(asked, account.clone(), rest).await;
                    asked.noted(&account, made).await
                }
                _ => Err(NOT_THERE),
            }
        }
        (["dicom-web", rest @ ..], post) => {
            let account = match other_program(asked).await? {
                Ok(account) => account,
                Err(refused) => return Ok(refused),
            };
            if post {
                return Err(Refusal(405, "storing is not offered"));
            }
            let made = dicomweb::answer(asked, account.clone(), rest).await;
            asked.noted(&account, made).await
        }
        (["wado"], false) => match other_program(asked).await? {
            Ok(account) => {
                let made = dicomweb::wado_uri(asked, account.clone()).await;
                asked.noted(&account, made).await
            }
            Err(refused) => Ok(refused),
        },
        _ => Err(NOT_THERE),
    }
}

fn held(wait: Duration) -> Response<Answer> {
    let mut out = refuse(429, "too many attempts; try again later");
    let seconds = wait.as_secs().max(1);
    out.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
    out
}

/// By name and password in the request, or by a session.
async fn other_program(asked: &Asked) -> Outcome<Result<Account, Response<Answer>>> {
    let headers = &asked.parts.headers;
    if let Some((name, password)) = parse::basic(headers)? {
        let from = asked.line.from;
        return match asked.site.basic(&name, &password, from).await {
            Ok(Ok(account)) => Ok(Ok(account)),
            Ok(Err(wait)) => Ok(Err(held(wait))),
            Err(Refusal(401, why)) => Ok(Err(challenge(asked, why))),
            Err(refusal) => Err(refusal),
        };
    }
    Ok(match asked.session().await {
        Some(account) => Ok(account),
        None => Err(challenge(asked, "please log in")),
    })
}

/// A browser is not asked for a password: it would keep it, and send it with every request
/// that any site makes it send.
fn challenge(asked: &Asked, why: &str) -> Response<Answer> {
    let mut out = refuse(401, why);
    if !asked.parts.headers.contains_key("sec-fetch-mode") {
        let basic = HeaderValue::from_static("Basic realm=\"DICOMweb\", charset=\"UTF-8\"");
        out.headers_mut().insert(header::WWW_AUTHENTICATE, basic);
    }
    out
}

async fn read(mut body: Incoming) -> Outcome<Vec<u8>> {
    const LARGE: Refusal = Refusal(413, "this is too large");
    if body.size_hint().lower() > BODY as u64 {
        return Err(LARGE);
    }
    let reading = async {
        let mut out = Vec::new();
        loop {
            let next = std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx));
            let Some(frame) = next.await else {
                return Ok(out);
            };
            let frame = frame.map_err(|_| Refusal(400, "the request broke off"))?;
            let data: Bytes = frame.into_data().unwrap_or_default();
            if out.len() + data.len() > BODY {
                return Err(LARGE);
            }
            out.extend_from_slice(&data);
        }
    };
    let read = timeout(BODY_TIME, reading).await;
    read.map_err(|_| Refusal(408, "this took too long"))?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogIn {
    name: String,
    password: String,
}

async fn log_in(asked: &Asked, body: Incoming) -> Outcome<Response<Answer>> {
    let bytes = read(body).await?;
    let given: LogIn =
        serde_json::from_slice(&bytes).map_err(|_| Refusal(400, "this cannot be read"))?;
    let (site, from) = (&asked.site, asked.line.from);
    let (account, stored) = match site.log_in(&given.name, &given.password, from).await? {
        Ok(found) => found,
        Err(wait) => return Ok(held(wait)),
    };
    let opened = site
        .open_session(account.id, stored, asked.cookie())
        .await?;
    asked.log(&account, Action::LogIn, None).await;
    let mut out = json(&serde_json::json!({
        "proof": opened.proof,
        "name": account.name,
        "files": account.files,
        "upload": account.upload,
        "all": account.albums.is_none(),
        "ends": asked.ends(&opened.cookie),
    }));
    let age = crate::session::LONGEST.as_secs();
    let cookie = cookie_header(asked.line.tls, &opened.cookie, age);
    out.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(out)
}
