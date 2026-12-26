//! Steps of the part "serve" for the web server: a study is shared with an account that has a
//! last day and may bring files, and a real browser uses it.

use super::Step;
use super::base::ShowTab;
use super::browser::Narrow;
use super::network::{Browser, web, with_web};
use super::serve::step;
use crate::app::App;
use crate::feature::{Command, FeatureTab, Kind, Request};
use crate::web::{AccountForm, TAB};
use viewer_library::{StudyId, StudyQuery};
use viewer_web::{Action, WebState};

const PORT: u16 = 21122;
const NAME: &str = "guest";
const PASSWORD: &str = "seven quiet lamps";
/// What the browser brings.
const BROUGHT: &str = "EX-9001";

fn study(app: &App, patient: &str) -> Result<Option<StudyId>, String> {
    let library = app.library().ok_or("no library")?;
    let rows = library.studies(&StudyQuery::default());
    let rows = rows.map_err(|e| e.to_string())?.rows;
    Ok(rows.iter().find(|r| r.patient_id == patient).map(|r| r.id))
}

fn share(app: &mut App) -> Result<(), String> {
    let study = study(app, "EX-2000")?.ok_or("a made-up study is missing")?;
    app.request(Request::To(Kind::Web, Command::ShareStudies(vec![study])));
    Ok(())
}

/// The form is on the screen, and nothing in it is allowed yet.
fn form(app: &mut App) -> Result<(), String> {
    with_web(app, |page, _| {
        let form = AccountForm::default();
        if form.files || form.upload {
            return Err("a new account may do more than look".into());
        }
        page.account = Some(AccountForm {
            name: NAME.into(),
            password: PASSWORD.into(),
            again: PASSWORD.into(),
            some: true,
            upload: true,
            last_day: "2099-12-31".into(),
            ..form
        });
        Ok(())
    })
}

fn save(app: &mut App) -> Result<(), String> {
    with_web(app, |page, link| {
        page.save_account(link);
        page.account_wrong.clone().map_or(Ok(()), Err)
    })
}

fn saved(app: &mut App) -> Result<bool, String> {
    let page = web(app)?;
    if let Some(wrong) = &page.account_wrong {
        return Err(wrong.clone());
    }
    let accounts = page.news.as_ref().map_or(0, |n| n.accounts.len());
    Ok(page.settled() && page.account.is_none() && accounts == 1)
}

fn choose(app: &mut App) -> Result<(), String> {
    with_web(app, |page, link| {
        let news = page.news.as_ref().ok_or("nothing is known")?;
        let id = news.accounts.first().ok_or("no account")?.id;
        let share = page.share.as_mut().ok_or("nothing to share")?;
        (share.accounts, share.last_day) = (vec![id], "2099-06-30".into());
        page.save_share(link);
        Ok(())
    })
}

fn shared(app: &mut App) -> Result<bool, String> {
    let page = web(app)?;
    let account = page.news.as_ref().and_then(|n| n.accounts.first());
    Ok(page.settled() && page.share.is_none() && account.is_some_and(|a| a.shared.len() == 1))
}

/// For this computer only.
fn switch(app: &mut App) -> Result<(), String> {
    with_web(app, |page, link| {
        let form = page.form.as_mut().ok_or("no form")?;
        (form.enabled, form.others, form.port) = (true, false, PORT.to_string());
        page.save(link, false);
        page.wrong.clone().map_or(Ok(()), Err)
    })
}

fn runs(app: &mut App) -> Result<bool, String> {
    match web(app)?.news.as_ref().map(|n| &n.state) {
        Some(WebState::Failed(why)) => Err((*why).into()),
        Some(WebState::Running { others, .. }) if *others => Err("it is open to others".into()),
        Some(WebState::Running { .. }) => Ok(true),
        _ => Ok(false),
    }
}

/// The study list has the files, and the log says whose they are.
fn arrived(app: &mut App) -> Result<bool, String> {
    if std::env::var_os("VIEWER_FLOW_UPLOAD").is_none() {
        return Ok(true);
    }
    let study = study(app, BROUGHT)?.ok_or("what was brought is missing")?;
    let library = app.library().ok_or("no library")?;
    let files = library.study_files(study).map_err(|e| e.to_string())?.len();
    if files != 3 {
        return Err(format!("{files} files instead of 3"));
    }
    let log = &web(app)?.news.as_ref().ok_or("nothing is known")?.access;
    let line = log.iter().find(|a| a.action == Action::Upload);
    let listed = (0..50).any(|i| app.browser.row(i).is_some_and(|r| r.id == study));
    Ok(listed && line.is_some_and(|l| l.count == 4 && l.study == Some(study)))
}

/// The form of the account, with what is shared.
fn edit(app: &mut App) -> Result<(), String> {
    with_web(app, |page, _| {
        let news = page.news.as_ref().ok_or("nothing is known")?;
        let account = news.accounts.first().ok_or("no account")?.clone();
        page.edit(&account);
        Ok(())
    })
}

fn off(app: &mut App) -> Result<(), String> {
    with_web(app, |page, link| {
        page.account = None;
        page.form.as_mut().ok_or("no form")?.enabled = false;
        page.save(link, false);
        Ok(())
    })
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let show = |_: &App| Ok(Request::Show(FeatureTab(Kind::Web, TAB)));
    let ready = |app: &mut App| Ok(web(app)?.settled());
    vec![
        Box::new(ShowTab::new("web", FeatureTab(Kind::Web, TAB), show)),
        step("share", share, |app| Ok(web(app)?.share.is_some())),
        step("guest", form, ready),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        step("guest-made", save, saved),
        step("shared", choose, shared),
        step("web-on", switch, runs),
        Box::new(Browser::new(
            "browser",
            "VIEWER_FLOW_UPLOAD",
            [NAME, PASSWORD],
        )),
        step("brought", |_| Ok(()), arrived),
        step("guest-again", edit, ready),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        step("web-off", off, |app| {
            let news = web(app)?.news.as_ref();
            Ok(news.is_some_and(|n| n.state == WebState::Off))
        }),
    ]
}
