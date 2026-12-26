//! The tab with a web server on a loopback port.

use super::*;
use crate::app::App;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

const PASSWORD: &str = "seven quiet lamps";

fn page(app: &App) -> Option<&Page> {
    Some(&app.features.web.desk.as_ref()?.page)
}

fn with_page<R>(p: &mut Program, work: impl FnOnce(&mut Page, &Link) -> R) -> R {
    let desk = app(p).features.web.desk.as_mut().unwrap();
    work(&mut desk.page, &desk.link)
}

pub(super) fn settled(app: &App) -> bool {
    page(app).is_some_and(Page::settled)
}

fn news(p: &mut Program) -> &News {
    page(app(p)).unwrap().news.as_ref().unwrap()
}

fn open_tab(p: &mut Program) {
    app(p).request(Request::Show(FeatureTab(Kind::Web, TAB)));
    until(p, "web server", settled);
}

/// The first line of the answer.
fn get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    answer.lines().next().unwrap_or_default().to_owned()
}

#[test]
fn nothing_listens_before_somebody_switches_it_on() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    // Not even its files are made.
    assert!(app(&mut p).features.web.desk.is_none());
    assert!(!folder.path().join("library/web").exists());
    open_tab(&mut p);
    assert_eq!(news(&mut p).state, WebState::Off);
    let settings = news(&mut p).settings.clone();
    assert!(!settings.enabled && !settings.others && news(&mut p).accounts.is_empty());

    // Without an account it stays off.
    with_page(&mut p, |page, link| {
        page.form.as_mut().unwrap().enabled = true;
        page.save(link, false);
    });
    until(&mut p, "refused", settled);
    assert!(page(app(&mut p)).unwrap().wrong.is_some());
    assert_eq!(news(&mut p).state, WebState::Off);
}

#[test]
fn an_account_a_page_and_a_second_question() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    open_tab(&mut p);
    p.get_by_label("New account").click();
    p.step();
    with_page(&mut p, |page, link| {
        let form = page.account.as_mut().unwrap();
        form.name = "ward".into();
        form.password = PASSWORD.into();
        page.save_account(link);
        assert!(
            page.account_wrong
                .as_ref()
                .unwrap()
                .contains("not the same")
        );
        page.account.as_mut().unwrap().again = PASSWORD.into();
        page.save_account(link);
    });
    until(&mut p, "account", |a| {
        settled(a) && page(a).unwrap().account.is_none()
    });
    assert_eq!(news(&mut p).accounts[0].name, "ward");

    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    with_page(&mut p, |page, link| {
        let form = page.form.as_mut().unwrap();
        (form.enabled, form.port) = (true, port.to_string());
        page.save(link, false);
        assert!(!page.asks);
    });
    let runs = |others: bool| {
        move |a: &App| match page(a).and_then(|p| p.news.as_ref()).map(|n| &n.state) {
            Some(WebState::Running { others: now, .. }) => *now == others,
            _ => false,
        }
    };
    until(&mut p, "on", runs(false));
    assert!(app(&mut p).features.web.warning().is_none());
    assert_eq!(get(port, "/"), "HTTP/1.1 200 OK");
    assert!(get(port, "/api/studies").contains("401"));

    // Others need a certificate first, and then a clear yes.
    with_page(&mut p, |page, link| {
        page.form.as_mut().unwrap().others = true;
        page.save(link, false);
        assert!(page.wrong.as_ref().unwrap().contains("certificate"));
        page.make_certificate(link);
    });
    until(&mut p, "certificate", settled);
    with_page(&mut p, |page, link| page.save(link, false));
    p.step();
    p.step();
    assert!(page(app(&mut p)).unwrap().asks);
    assert!(!news(&mut p).settings.others);
    p.get_by_label("Cancel");
    p.get_by_label("Let other computers in");
    // The whole question can be read in a narrow window, also after a wide one.
    p.set_size(eframe::egui::vec2(700.0, 700.0));
    p.run_steps(3);
    let text = p.get_by_label_contains("Do not make the port reachable");
    assert!(text.rect().right() <= 700.0, "{:?}", text.rect());
    // Not answered with yes here: a test does not open the computer that it runs on.
    with_page(&mut p, |page, link| {
        let form = page.form.as_mut().unwrap();
        form.others = false;
        page.save(link, false);
    });
    until(&mut p, "encrypted", |a| {
        let news = page(a).unwrap().news.as_ref().unwrap();
        matches!(
            &news.state,
            WebState::Running {
                fingerprint: Some(_),
                ..
            }
        )
    });
    assert!(page::addresses(news(&mut p))[0].starts_with("https://127.0.0.1:"));
}

/// From the list of studies to an account that sees only this.
#[test]
fn a_study_is_shared_and_taken_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let study = app(&mut p).browser.row(0).unwrap().id;
    let command = Command::ShareStudies(vec![study]);
    app(&mut p).request(Request::To(Kind::Web, command));
    until(&mut p, "web server", settled);
    p.run_steps(3);
    p.get_by_label_contains("There is no account that is kept to some studies");
    p.get_by_label("New account for it").click();
    p.run_steps(3);
    p.get_by_label("Without an album it sees only what you share with it.");
    with_page(&mut p, |page, link| {
        let form = page.account.as_mut().unwrap();
        assert!(form.some && !form.files && !form.upload && form.last_day.is_empty());
        form.name = "guest".into();
        (form.password, form.again) = (PASSWORD.into(), PASSWORD.into());
        form.last_day = "tomorrow".into();
        page.save_account(link);
        let wrong = page.account_wrong.as_ref().unwrap();
        assert!(wrong.contains(&crate::browser::date_example()));
        page.account.as_mut().unwrap().last_day = "2099-12-31".into();
        page.save_account(link);
    });
    until(&mut p, "account", |a| {
        settled(a) && page(a).unwrap().account.is_none()
    });
    p.run_steps(3);
    let account = news(&mut p).accounts[0].clone();
    assert!(!account.upload && account.albums == Some(vec![]) && account.until.is_some());
    p.get_by_label("until 2099-12-31");
    p.get_by_role_and_label(eframe::egui::accesskit::Role::CheckBox, "guest")
        .click();
    p.run_steps(2);
    with_page(&mut p, |page, link| {
        page.share.as_mut().unwrap().last_day = "soon".into();
        page.save_share(link);
        let wrong = page.account_wrong.as_ref().unwrap();
        assert!(wrong.contains(&crate::browser::date_example()));
        page.share.as_mut().unwrap().last_day = "2098-02-28".into();
    });
    p.run_steps(2);
    p.get_by_label("Share 1 study").click();
    until(&mut p, "shared", |a| {
        settled(a) && page(a).unwrap().share.is_none()
    });
    let [share] = news(&mut p).accounts[0].shared[..] else {
        panic!("one share");
    };
    assert!(share.study == study && share.until.is_some() && share.images > 0);
    p.run_steps(3);
    p.get_by_label_contains("1 shared study");
    p.get_by_role_and_label(eframe::egui::accesskit::Role::Button, "guest")
        .click();
    p.run_steps(3);
    p.get_by(|n| {
        let name = n.label().unwrap_or_default();
        name.starts_with("Take back: ") && name.ends_with(", until 2098-02-28")
    })
    .click();
    until(&mut p, "taken back", |a| {
        let news = page(a).unwrap().news.as_ref().unwrap();
        settled(a) && news.accounts[0].shared.is_empty()
    });
    // The form is still there.
    assert!(page(app(&mut p)).unwrap().account.is_some());
}
