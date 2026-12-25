//! What must not work.

use super::*;

#[test]
fn nothing_without_logging_in() {
    let house = House::new();
    let (study, series) = (house.id(1).0, house.series(1));
    let uid = study_uid(1);
    for target in [
        "/api/session".to_owned(),
        "/api/studies".into(),
        format!("/api/studies/{study}"),
        format!("/api/studies/{study}/series/{series}/picture"),
        format!("/api/studies/{study}/series/{series}/frames/0"),
        "/dicom-web/studies".into(),
        format!("/dicom-web/studies/{uid}"),
        format!("/dicom-web/studies/{uid}/metadata"),
        format!("/wado?requestType=WADO&studyUID={uid}&seriesUID={uid}.1&objectUID={uid}.1.1"),
    ] {
        let reply = get(house.port, &target, "");
        assert_eq!(reply.status, 401, "{target}");
        assert!(!reply.text().contains("ID1"));
    }
    assert_eq!(get(house.port, "/api/download/0", "").status, 404);
    for target in [
        "/web.sqlite",
        "/library.sqlite",
        "/api",
        "/pages/app.js",
        "//",
        "/x",
    ] {
        let status = get(house.port, target, "").status;
        assert!([401, 404].contains(&status), "{target} {status}");
    }
    // The pages say nothing of the library.
    for target in ["/", "/app.js", "/style.css", "/icon.svg"] {
        let reply = get(house.port, target, "");
        assert_eq!(reply.status, 200);
        assert!(!reply.text().contains("ID1"));
    }
}

#[test]
fn one_secret_alone_is_worth_nothing() {
    let house = House::new();
    let all = house.log_in("all");
    let ward = house.log_in("ward");
    assert_eq!(all.get("/api/studies").status, 200);
    let cookie = format!("Cookie: viewer={}\r\n", all.cookie);
    let proof = format!("X-Viewer-Proof: {}\r\n", all.proof);
    let mixed = Browser {
        proof: ward.proof.clone(),
        ..all.clone()
    };
    for headers in [&cookie, &proof, &mixed.headers()] {
        assert_eq!(get(house.port, "/api/studies", headers).status, 401);
        assert_eq!(get(house.port, "/dicom-web/studies", headers).status, 401);
        assert_eq!(post(house.port, "/api/logout", headers, "{}").status, 401);
    }
    // Two cookies: one may be from somebody else.
    let both = format!("{}Cookie: viewer={}\r\n", all.headers(), "0".repeat(64));
    assert_eq!(get(house.port, "/api/studies", &both).status, 401);

    assert_eq!(all.post("/api/logout", "{}").status, 200);
    assert_eq!(all.get("/api/studies").status, 401);
    assert_eq!(ward.get("/api/studies").status, 200);
}

#[test]
fn a_session_is_new_each_time_and_its_cookie_is_closed_to_scripts() {
    let house = House::new();
    let old = house.log_in("all");
    // Somebody has put a cookie of their own there before.
    let body = log_in_body("all", PASSWORD);
    let planted = format!("Cookie: viewer={}\r\n", old.cookie);
    let reply = post(house.port, "/api/login", &planted, &body);
    let cookie = reply.header("set-cookie").unwrap().to_owned();
    assert!(!cookie.contains(&old.cookie));
    for word in [
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=",
    ] {
        assert!(cookie.contains(word), "{word}");
    }
    assert!(!cookie.contains("Domain"));
    assert_eq!(old.get("/api/studies").status, 401);
}

#[test]
fn other_sites_and_other_names_are_refused() {
    let house = House::new();
    let all = house.log_in("all");
    let port = house.port;
    let with = |host: &str, more: &str| {
        let request = format!(
            "GET /api/studies HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{}{more}\r\n",
            all.headers()
        );
        raw(port, &request).unwrap().status
    };
    let own = format!("127.0.0.1:{port}");
    assert_eq!(with(&own, ""), 200);
    // DNS rebinding: a page of somebody else whose name now leads to this computer.
    assert_eq!(with(&format!("rebound.example:{port}"), ""), 421);
    assert_eq!(with("rebound.example", ""), 421);
    assert_eq!(with("127.0.0.1", "Sec-Fetch-Site: same-origin\r\n"), 421);
    assert_eq!(with(&own, "Origin: http://evil.example\r\n"), 403);
    assert_eq!(with(&own, "Origin: null\r\n"), 403);

    // CSRF, with everything that a browser would send by itself, and even the proof.
    let body = log_in_body("all", PASSWORD);
    for (origin, kind) in [
        ("http://evil.example", "application/json"),
        ("null", "application/json"),
        (&*format!("http://{own}"), "text/plain"),
        (
            &*format!("http://{own}"),
            "application/x-www-form-urlencoded",
        ),
    ] {
        for target in ["/api/logout", "/api/login"] {
            let request = format!(
                "POST {target} HTTP/1.1\r\nHost: {own}\r\nConnection: close\r\nOrigin: {origin}\r\n\
                 Content-Type: {kind}\r\nContent-Length: {}\r\n{}\r\n{body}",
                body.len(),
                all.headers().replace("Sec-Fetch-Site: same-origin\r\n", ""),
            );
            let status = raw(port, &request).unwrap().status;
            assert!([403, 415].contains(&status), "{origin} {kind} {status}");
        }
    }
    assert_eq!(all.get("/api/studies").status, 200);
    // No other site may read anything, and none is told that it may.
    let preflight = format!(
        "OPTIONS /api/studies HTTP/1.1\r\nHost: {own}\r\nConnection: close\r\n\
         Origin: http://evil.example\r\nAccess-Control-Request-Method: GET\r\n\r\n"
    );
    let reply = raw(port, &preflight).unwrap();
    assert_eq!(reply.status, 405);
    let cors = |r: &Reply| {
        let mut names = r.headers.iter();
        names.any(|(n, _)| n.starts_with("access-control"))
    };
    assert!(!cors(&reply) && !cors(&all.get("/api/studies")));
}

#[test]
fn every_answer_has_the_headers() {
    let house = House::new();
    let all = house.log_in("all");
    for reply in [
        get(house.port, "/", ""),
        get(house.port, "/nothing", ""),
        all.get("/api/studies"),
        all.get("/dicom-web/studies"),
        all.get("/..%2f..%2fetc/passwd"),
    ] {
        let policy = reply.header("content-security-policy").unwrap();
        assert!(policy.starts_with("default-src 'none'; script-src 'self';"));
        assert!(!policy.contains("unsafe") && policy.contains("frame-ancestors 'none'"));
        assert_eq!(reply.header("cache-control"), Some("no-store"));
        assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(
            reply.header("cross-origin-resource-policy"),
            Some("same-origin")
        );
        assert!(reply.header("server").is_none());
    }
}

/// The pages hold nothing that the policy would stop, and never put text in as HTML.
#[test]
fn the_pages_keep_to_their_policy() {
    let html = include_str!("../pages/index.html");
    let script = include_str!("../pages/app.js");
    let style = include_str!("../pages/style.css");
    assert_eq!(html.matches("<script").count(), 1);
    for word in [
        " style=",
        " onclick",
        " onload",
        "javascript:",
        "http://",
        "https://",
    ] {
        assert!(!html.contains(word), "{word}");
    }
    for word in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
        "Function(",
        "localStorage",
        "http://",
        "https://",
    ] {
        assert!(!script.contains(word), "{word}");
    }
    assert!(!style.contains("url(") && !style.contains("@import"));
}

#[test]
fn an_account_sees_only_its_albums() {
    let house = House::new();
    let ward = house.log_in("ward");
    let list = ward.get("/api/studies").json();
    let ids: Vec<i64> = list["studies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [house.id(2).0]);
    // A search does not get around it.
    let found = ward.get("/api/studies?text=ID1").json();
    assert_eq!(found["studies"].as_array().unwrap().len(), 0);

    let (own, other) = (house.id(2).0, house.id(1).0);
    let (own_series, other_series) = (house.series(2), house.series(1));
    let uid = study_uid(1);
    assert_eq!(ward.get(&format!("/api/studies/{own}")).status, 200);
    let frame = |study: i64, series: i64| {
        let target = format!("/api/studies/{study}/series/{series}");
        [
            ward.get(&format!("{target}/frames/0")).status,
            ward.get(&format!("{target}/picture")).status,
        ]
    };
    assert_eq!(frame(own, own_series), [200, 200]);
    // Also not with the number of a series of somebody else in the own study.
    for (study, series) in [
        (other, other_series),
        (own, other_series),
        (other, own_series),
    ] {
        assert_eq!(frame(study, series), [404, 404]);
    }
    // The same answer as for a study that does not exist.
    let hidden = ward.get(&format!("/api/studies/{other}"));
    let nothing = ward.get("/api/studies/999999");
    assert_eq!((hidden.status, &hidden.body), (404, &nothing.body));

    for target in [
        format!("/dicom-web/studies?StudyInstanceUID={uid}"),
        "/dicom-web/studies?PatientID=ID1".into(),
    ] {
        let reply = house.dicomweb("ward", &target, "");
        assert_eq!((reply.status, reply.text()), (200, "[]".into()));
    }
    for target in [
        format!("/dicom-web/studies/{uid}/metadata"),
        format!("/dicom-web/studies/{uid}/series"),
        format!("/dicom-web/studies/{uid}/series/{uid}.1/instances/{uid}.1.1/rendered"),
        // The series and the image of study 1 in study 2.
        format!(
            "/dicom-web/studies/{}/series/{uid}.1/instances/{uid}.1.1/rendered",
            study_uid(2)
        ),
        format!("/wado?requestType=WADO&studyUID={uid}&seriesUID={uid}.1&objectUID={uid}.1.1"),
    ] {
        assert_eq!(house.dicomweb("ward", &target, "").status, 404, "{target}");
    }
    // This account may look, but not take files.
    let mine = study_uid(2);
    let files = format!("/dicom-web/studies/{mine}");
    assert_eq!(house.dicomweb("ward", &files, "").status, 403);
    let frames = format!("{files}/series/{mine}.1/instances/{mine}.1.1/frames/1");
    assert_eq!(house.dicomweb("ward", &frames, "").status, 403);
    let ticket = ward.post(&format!("/api/studies/{own}/ticket"), "{}");
    assert_eq!(ticket.status, 403);

    // Out of the album: gone at once.
    let album = house.library.albums().unwrap();
    let album = album.iter().find(|a| a.name == "Ward").unwrap().id;
    house
        .library
        .remove_from_album(album, &[house.id(2)])
        .unwrap();
    assert_eq!(ward.get(&format!("/api/studies/{own}")).status, 404);
    house.library.delete_album(album).unwrap();
    let list = ward.get("/api/studies").json();
    assert_eq!(list["studies"].as_array().unwrap().len(), 0);
}

/// The user sees merged studies as one. An account of the web server that may see one of them
/// gets nothing of the other, which is of another patient here.
#[test]
fn a_merged_study_does_not_open_the_other_one() {
    let house = House::new();
    let (own, other) = (house.id(2), house.id(1));
    let (own_series, other_series) = (house.series(2), house.series(1));
    let before = house.log_in("ward").get(&format!("/api/studies/{}", own.0));
    house.library.merge_studies(own, &[other]).unwrap();
    assert_eq!(house.library.series(own).unwrap().len(), 2);

    let ward = house.log_in("ward");
    let list = ward.get("/api/studies").json();
    let list = list["studies"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"].as_i64(), Some(own.0));
    let found = ward.get("/api/studies?text=ID1").json();
    assert_eq!(found["studies"].as_array().unwrap().len(), 0);
    // Also no number of images, and no kind of series, that comes from the other one.
    let after = ward.get(&format!("/api/studies/{}", own.0));
    assert_eq!((after.status, after.text()), (200, before.text()));
    for study in [own.0, other.0] {
        let target = format!("/api/studies/{study}/series/{other_series}");
        for what in ["frames/0", "picture"] {
            assert_eq!(ward.get(&format!("{target}/{what}")).status, 404);
        }
    }
    let target = format!("/api/studies/{}/series/{own_series}/frames/0", own.0);
    assert_eq!(ward.get(&target).status, 200);
    assert_eq!(ward.get(&format!("/api/studies/{}", other.0)).status, 404);

    let (mine, uid) = (study_uid(2), study_uid(1));
    for target in [
        format!("/dicom-web/studies/{uid}/metadata"),
        format!("/dicom-web/studies/{mine}/series/{uid}.1/metadata"),
        format!("/dicom-web/studies/{mine}/series/{uid}.1/instances/{uid}.1.1/rendered"),
        format!("/wado?requestType=WADO&studyUID={mine}&seriesUID={uid}.1&objectUID={uid}.1.1"),
    ] {
        assert_eq!(house.dicomweb("ward", &target, "").status, 404, "{target}");
    }
    let series = format!("/dicom-web/studies/{mine}/series");
    let series = house.dicomweb("ward", &series, "").json();
    assert_eq!(series.as_array().unwrap().len(), 1);
    let images = format!("/dicom-web/studies/{mine}/metadata");
    let images = house.dicomweb("ward", &images, "").json();
    assert_eq!(images.as_array().unwrap().len(), 2);

    // Who may see both finds both, each under its own patient.
    let all = house.log_in("all").get("/api/studies").json();
    assert_eq!(all["studies"].as_array().unwrap().len(), 3);
    let theirs = format!("/dicom-web/studies/{uid}/metadata");
    let theirs = house.dicomweb("all", &theirs, "").json();
    assert_eq!(theirs.as_array().unwrap().len(), 2);
}

#[test]
fn paths_and_values_from_outside_lead_nowhere() {
    let house = House::new();
    let all = house.log_in("all");
    let study = house.id(1).0;
    for target in [
        "/../web.sqlite",
        "/..%2fweb.sqlite",
        "/%2e%2e/web.sqlite",
        "/api/studies/..",
        "/api/studies/1%20OR%201=1",
        "/api/studies/-1",
        "/api/studies/1;DROP",
        "/api/studies/99999999999999999999999",
        "/dicom-web/studies/../../library.sqlite",
        "/dicom-web/studies/1.2'%20OR%20'1'='1",
        "/dicom-web/studies/C:%5cWindows",
        "/api/studies/%00",
        "/%ff%fe",
    ] {
        let status = all.get(target).status;
        assert!([400, 404].contains(&status), "{target} {status}");
    }
    let frames = format!("/api/studies/{study}/series/{}/frames", house.series(1));
    for bad in ["2", "4294967296", "-1", "x", ""] {
        let status = all.get(&format!("{frames}/{bad}")).status;
        assert!([400, 404].contains(&status), "{bad} {status}");
    }
    // Text that means something to SQL is only text.
    let found = all.get("/api/studies?text=%27%20OR%201%3D1%20--");
    assert_eq!(found.json()["studies"].as_array().unwrap().len(), 0);
    let wild = all.get("/dicom-web/studies?PatientName=%25").text();
    assert_eq!(wild, "[]");
}

#[test]
fn guessing_is_slowed_down_and_names_are_not_told() {
    let house = House::new();
    let attempt = |name: &str, password: &str| {
        let body = log_in_body(name, password);
        post(house.port, "/api/login", "", &body)
    };
    let known = attempt("all", "wrong password 1");
    let unknown = attempt("nobody", "wrong password 1");
    assert_eq!((known.status, unknown.status), (401, 401));
    assert_eq!(known.body, unknown.body);
    attempt("all", "wrong password 2");
    attempt("all", "wrong password 3");
    // Now also the right one has to wait, or its answer would tell it.
    let held = attempt("all", PASSWORD);
    assert_eq!(held.status, 429);
    let wait: u64 = held.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=5).contains(&wait));
    // The other door is the same.
    let secret = basic("all", PASSWORD);
    assert_eq!(get(house.port, "/dicom-web/studies", &secret).status, 429);
    // Somebody else is not held up.
    house.log_in("ward");

    wait_for("the log", || {
        let log = house.server.access(100).unwrap();
        log.iter().any(|a| a.action == Action::LogInHeld)
    });
    let log = house.server.access(100).unwrap();
    let failed = log
        .iter()
        .filter(|a| a.action == Action::LogInFailed)
        .map(|a| (a.account.clone(), a.count));
    let failed: Vec<_> = failed.collect();
    assert!(failed.contains(&(Some("all".into()), 3)) || failed.len() > 2);
    // What was typed as a name may be a password.
    assert!(!format!("{log:?}").contains("nobody"));
    assert!(log.iter().any(|a| a.action == Action::LogInHeld));
}

#[test]
fn many_guesses_at_once_do_not_help() {
    let house = House::new();
    let port = house.port;
    let tries: Vec<_> = (0..15)
        .map(|n| {
            std::thread::spawn(move || {
                let body = log_in_body("all", &format!("wrong password {n}"));
                post(port, "/api/login", "", &body).status
            })
        })
        .collect();
    let statuses: Vec<u16> = tries.into_iter().map(|t| t.join().unwrap()).collect();
    let tried = statuses.iter().filter(|s| **s == 401).count();
    assert_eq!(tried, 3, "{statuses:?}");
}

#[test]
fn another_password_or_right_ends_the_sessions() {
    let house = House::new();
    let accounts = house.server.accounts().unwrap();
    let all = accounts.iter().find(|a| a.name == "all").unwrap();
    let browser = house.log_in("all");
    let target = "/dicom-web/studies";
    assert_eq!(house.dicomweb("all", target, "").status, 200);
    let new = "another river 43 stones";
    house.server.set_password(all.id, new).unwrap();
    assert_eq!(browser.get("/api/studies").status, 401);
    assert_eq!(house.dicomweb("all", target, "").status, 401);
    let good = get(house.port, target, &basic("all", new));
    assert_eq!(good.status, 200);
    house.server.remove_account(all.id).unwrap();
    let gone = get(house.port, target, &basic("all", new));
    assert_eq!(gone.status, 401);

    let ward = house.log_in("ward");
    house.server.log_all_out();
    assert_eq!(ward.get("/api/studies").status, 401);
    assert_eq!(house.server.sessions(), 0);
}

#[test]
fn images_and_what_is_not_allowed_are_written_down() {
    let house = House::new();
    let lines = |name: &str, action: Action| {
        let log = house.server.access(100).unwrap().into_iter();
        let own = log.filter(|a| a.account.as_deref() == Some(name) && a.action == action);
        own.map(|a| (a.study, a.count)).collect::<Vec<_>>()
    };
    let ward = house.log_in("ward");
    let (own, other) = (house.id(2), house.id(1));
    let series = |study: u32| {
        format!(
            "/api/studies/{}/series/{}",
            house.id(study).0,
            house.series(study)
        )
    };
    assert_eq!(ward.get(&format!("{}/frames/0", series(2))).status, 200);
    assert_eq!(ward.get(&format!("{}/frames/1", series(2))).status, 200);
    assert_eq!(ward.get(&format!("{}/picture", series(2))).status, 200);
    wait_for("the images", || {
        lines("ward", Action::View) == [(Some(own), 3)]
    });

    // Six ways to somebody else's study, and two to files.
    let uid = study_uid(1);
    ward.get(&format!("/api/studies/{}", other.0));
    ward.get(&format!("{}/frames/0", series(1)));
    ward.get(&format!("{}/picture", series(1)));
    ward.post(&format!("/api/studies/{}/ticket", other.0), "{}");
    house.dicomweb("ward", &format!("/dicom-web/studies/{uid}/metadata"), "");
    let wado =
        format!("/wado?requestType=WADO&studyUID={uid}&seriesUID={uid}.1&objectUID={uid}.1.1");
    house.dicomweb("ward", &wado, "");
    ward.post(&format!("/api/studies/{}/ticket", own.0), "{}");
    house.dicomweb("ward", &format!("/dicom-web/studies/{}", study_uid(2)), "");
    // What does not exist is nobody's.
    ward.get("/api/studies/999999");
    wait_for("the refusals", || {
        let mut lines = lines("ward", Action::Refused);
        lines.sort();
        // The ticket for another study is refused before anybody looks for it.
        lines == [(Some(other), 6), (Some(own), 2)] || lines == [(Some(own), 2), (Some(other), 6)]
    });
}

/// Attempts without an account cost next to nothing, and nobody else notices them.
#[test]
fn a_flood_of_log_ins_does_not_hold_up_the_others() {
    let house = House::new();
    let ward = house.log_in("ward");
    let port = house.port;
    let flood: Vec<_> = (0..8)
        .map(|n| {
            std::thread::spawn(move || {
                let tries = (0..100).map(|i| {
                    let body = log_in_body("all", &format!("wrong password {n} {i}"));
                    post(port, "/api/login", "", &body).status
                });
                tries.filter(|s| *s == 429).count() as u32
            })
        })
        .collect();
    for _ in 0..20 {
        assert_eq!(ward.get("/api/studies").status, 200);
    }
    let held: u32 = flood.into_iter().map(|f| f.join().unwrap()).sum();
    assert!(held > 700, "{held}");
    let counted = || {
        let log = house.server.access(1000).unwrap();
        let held = log.iter().filter(|a| a.action == Action::LogInHeld);
        let counts: Vec<u32> = held.map(|a| a.count).collect();
        (counts.len(), counts.iter().sum::<u32>())
    };
    // One line with a number.
    wait_for("the count", || counted() == (1, held));
}

/// A browser that is asked for a password keeps it and sends it for every site.
#[test]
fn a_browser_is_never_asked_for_a_password() {
    let house = House::new();
    let program = get(house.port, "/dicom-web/studies", "");
    assert!(program.header("www-authenticate").is_some());
    let browser = "Sec-Fetch-Mode: cors\r\nSec-Fetch-Site: same-origin\r\n";
    let browser = get(house.port, "/dicom-web/studies", browser);
    assert_eq!(browser.status, 401);
    assert!(browser.header("www-authenticate").is_none());
}

#[test]
fn the_log_and_the_traces_name_no_patient() {
    let house = House::new();
    let all = house.log_in("all");
    let study = house.id(1);
    all.get("/api/studies?text=script");
    all.get(&format!("/api/studies/{}", study.0));
    house.dicomweb("all", "/dicom-web/studies?PatientName=*script*", "");
    wait_for("the log", || house.server.access(10).unwrap().len() >= 4);
    let log = house.server.access(10).unwrap();
    let opened = log.iter().find(|a| a.action == Action::Open).unwrap();
    assert_eq!(opened.study, Some(study));
    assert_eq!(opened.account.as_deref(), Some("all"));
    assert_eq!(opened.from, "127.0.0.1");
    let all = format!("{log:?}");
    for word in ["script", "ID1", "Thorax", "999.1"] {
        assert!(!all.contains(word), "{word}");
    }
    // Nor does the file.
    let bytes = std::fs::read(house.library.root().join("web/web.sqlite")).unwrap();
    let wal = std::fs::read(house.library.root().join("web/web.sqlite-wal")).unwrap_or_default();
    for word in [&b"script"[..], b"Thorax", PASSWORD.as_bytes()] {
        let holds = |b: &[u8]| b.windows(word.len()).any(|w| w == word);
        assert!(!holds(&bytes) && !holds(&wal));
    }
}

/// STOW-RS is left out, also for those who may take files.
#[test]
fn nothing_can_be_stored() {
    let house = House::new();
    let secret = basic("all", PASSWORD);
    let target = "/dicom-web/studies";
    assert_eq!(post(house.port, target, &secret, "{}").status, 405);
    for method in ["PUT", "DELETE", "PATCH"] {
        let request = format!(
            "{method} {target}/{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n{secret}\r\n",
            study_uid(1),
            house.port
        );
        assert_eq!(raw(house.port, &request).unwrap().status, 405);
    }
}
