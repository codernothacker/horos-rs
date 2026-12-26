//! Studies for one account, and the last day of an account.

use super::page::{AccountForm, Page};
use super::{Answer, Link, News};
use crate::browser::{date_example, read_date};
use crate::pacs::widgets::{button, count, date_field, hint, main_button, title};
use crate::theme;
use chrono::{Days, Local, NaiveDate, NaiveTime, TimeZone};
use eframe::egui::{Label, Ui};
use viewer_library::{Library, StudyId, UnixTime, display_name};
use viewer_web::AccountId;

/// Names of studies that are written out.
const NAMED: usize = 4;

/// Studies that somebody is to see, and who.
#[derive(Clone, Default)]
pub struct Share {
    /// With what is merged into them, as each stands for itself in the browser.
    pub studies: Vec<StudyId>,
    names: Vec<String>,
    pub accounts: Vec<AccountId>,
    /// `YYYY-MM-DD`, or empty for no end.
    pub last_day: String,
}

/// As a person calls it. `None` when it is not there any more.
pub fn name(library: &Library, study: StudyId) -> Option<String> {
    let row = library.separate_study(study).ok()??;
    let day = NaiveDate::parse_from_str(&row.study_date, "%Y%m%d");
    let day = day.map(|d| d.to_string()).unwrap_or_default();
    let parts = [display_name(&row.patient_name), day, row.description];
    let parts: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    Some(match parts.is_empty() {
        true => "a study without a name".into(),
        false => parts.join(", "),
    })
}

/// The moment after the last day, in the time of this computer.
pub fn end_of(day: &str) -> Result<Option<UnixTime>, String> {
    let wrong = || format!("The last day is a date like {}.", date_example());
    let Some(day) = read_date(day).map_err(|_| wrong())? else {
        return Ok(None);
    };
    let wrong = |_| wrong();
    let read = NaiveDate::parse_from_str(&day, "%Y%m%d").map_err(wrong)?;
    let wrong = "This last day is too far away.";
    let next = read.checked_add_days(Days::new(1)).ok_or(wrong)?;
    // Where the clocks change at midnight, that hour may not be there.
    let mut hours = (0..4).filter_map(|h| NaiveTime::from_hms_opt(h, 0, 0));
    let start = hours.find_map(|h| Local.from_local_datetime(&next.and_time(h)).earliest());
    Ok(Some(start.ok_or(wrong)?.timestamp()))
}

pub fn last_day(until: UnixTime) -> String {
    let last = Local.timestamp_opt(until - 1, 0).single();
    last.map_or_else(String::new, |t| t.date_naive().to_string())
}

impl Share {
    /// `None` without studies.
    pub fn new(library: &Library, studies: &[StudyId]) -> Option<Self> {
        let mut out = Self::default();
        for study in studies {
            let parts = library.files_by_study(*study).unwrap_or_default();
            for id in std::iter::once(*study).chain(parts.iter().map(|p| p.0)) {
                if !out.studies.contains(&id)
                    && let Some(name) = name(library, id)
                {
                    out.studies.push(id);
                    out.names.push(name);
                }
            }
        }
        (!out.studies.is_empty()).then_some(out)
    }
}

impl Page {
    pub fn save_share(&mut self, link: &Link) {
        let Some(share) = self.share.clone().filter(|s| !s.accounts.is_empty()) else {
            return;
        };
        let until = match end_of(&share.last_day) {
            Ok(until) => until,
            Err(e) => return self.account_wrong = Some(e),
        };
        (self.account_wrong, self.saving) = (None, true);
        link.ask(move |server, post| {
            let mut each = share.accounts.iter();
            let done = each.try_for_each(|a| server.share(*a, &share.studies, until));
            post.send(Answer::Shared(done.map_err(|e| e.to_string())));
        });
    }

    pub(super) fn share(&mut self, ui: &mut Ui, news: &News, link: &Link) {
        let Some(mut share) = self.share.take() else {
            return;
        };
        title(ui, "Share with an account");
        for name in share.names.iter().take(NAMED) {
            ui.label(name);
        }
        if share.names.len() > NAMED {
            let more = share.names.len() - NAMED;
            ui.label(format!("and {}", count(more, "more study", "more studies")));
        }
        let some: Vec<_> = news
            .accounts
            .iter()
            .filter(|a| a.albums.is_some())
            .collect();
        let some_there = !some.is_empty();
        if !some_there {
            hint(
                ui,
                "There is no account that is kept to some studies. Make one below, with \"Only \
                 studies in these albums\": without an album it sees only what you share with it.",
            );
        } else if some.len() < news.accounts.len() {
            hint(
                ui,
                "Accounts that see all studies see these too, and are not listed.",
            );
        }
        // Without accounts the row would only be a gap.
        let boxes = |ui: &mut Ui| {
            for account in some {
                let mut on = share.accounts.contains(&account.id);
                if ui.checkbox(&mut on, &account.name).changed() {
                    share.accounts.retain(|a| *a != account.id);
                    if on {
                        share.accounts.push(account.id);
                    }
                }
            }
        };
        if some_there {
            ui.horizontal_wrapped(boxes);
        }
        ui.add_space(4.0);
        let example = "no end";
        date_field(ui, "Shared until this day", &mut share.last_day, example);
        hint(
            ui,
            "They see the images that are here now. Share a study again when more have come.",
        );
        let (mut save, mut close) = (false, false);
        ui.horizontal_wrapped(|ui| {
            let ready = !share.accounts.is_empty() && !self.saving;
            let text = count(share.studies.len(), "study", "studies");
            save = main_button(ui, &format!("Share {text}"), ready).clicked();
            let new = AccountForm {
                some: true,
                ..AccountForm::default()
            };
            if self.account.is_none() && button(ui, "New account for it", true).clicked() {
                self.account = Some(new);
                self.account_wrong = None;
            }
            close = button(ui, "Cancel sharing", true).clicked();
        });
        if !close {
            self.share = Some(share);
        }
        if save {
            self.save_share(link);
        }
    }

    /// In the form of an account: what is shared with it.
    pub(super) fn shared(&mut self, ui: &mut Ui, news: &News, id: AccountId, link: &Link) {
        let account = news.accounts.iter().find(|a| a.id == id);
        let Some(account) = account.filter(|a| !a.shared.is_empty()) else {
            return;
        };
        ui.colored_label(theme::DIM, "Shared with it");
        let mut back = None;
        for shared in &account.shared {
            ui.horizontal(|ui| {
                let gone = "a study that is not here any more";
                let name = news.studies.get(&shared.study).map_or(gone, String::as_str);
                let images = count(shared.images as usize, "image", "images");
                let last = shared.until.map(last_day).map(|day| {
                    let over = shared.has_ended(chrono::Utc::now().timestamp());
                    let word = if over { "ended after" } else { "until" };
                    format!(", {word} {day}")
                });
                let name = format!("{name}: {images}{}", last.unwrap_or_default());
                let take = button(ui, "Take back", !self.saving);
                take.widget_info(|| {
                    let name = format!("Take back: {name}");
                    eframe::egui::WidgetInfo::labeled(eframe::egui::Role::Button, true, name)
                });
                if take.clicked() {
                    back = Some(shared.study);
                }
                ui.add_space(4.0);
                ui.add(Label::new(&name).truncate());
            });
        }
        if let Some(study) = back {
            self.saving = true;
            link.ask(move |server, post| {
                let done = server.unshare(id, study).map_err(|e| e.to_string());
                // The form of the account stays open.
                post.send(Answer::TakenBack(done));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_day_is_a_whole_one() {
        assert_eq!(end_of("  "), Ok(None));
        for bad in ["31.12.2026", "2026-02-30", "soon", "2026"] {
            assert!(end_of(bad).is_err(), "{bad}");
        }
        for day in ["2026-12-31", "2028-02-29", "2026-03-29", "2026-10-25"] {
            let until = end_of(day).unwrap().unwrap();
            assert_eq!(last_day(until), day);
            // The day after begins there.
            assert_ne!(last_day(until + 1), day);
            let noon = NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap();
            let noon = noon.and_hms_opt(12, 0, 0).unwrap();
            let noon = Local.from_local_datetime(&noon).unwrap().timestamp();
            assert!((9 * 3600..=15 * 3600).contains(&(until - noon)));
        }
    }
}
