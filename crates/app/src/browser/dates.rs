//! Dates and ages as the study list shows them: in the short form that the user has chosen in
//! the system, as Horos does.

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike};
use std::sync::OnceLock;

struct Form {
    date: String,
    time: String,
}

#[cfg(test)]
thread_local! {
    /// As if the system wrote dates in this form.
    pub static WRITTEN: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// That of dates.
fn date_form() -> &'static str {
    #[cfg(test)]
    if let Some(form) = WRITTEN.get() {
        return form;
    }
    &form().date
}

/// In the letters of Windows, such as `M/d/yyyy` and `h:mm tt`.
fn form() -> &'static Form {
    static FORM: OnceLock<Form> = OnceLock::new();
    FORM.get_or_init(|| {
        let known = |text: Option<String>, sure: &str| {
            let text = text.filter(|t| t.contains('m') || (t.contains('d') && t.contains('M')));
            text.unwrap_or_else(|| sure.to_owned())
        };
        let [date, time] = of_system();
        Form {
            date: full_year(&known(date, "yyyy-MM-dd")),
            time: known(time, "HH:mm"),
        }
    })
}

#[cfg(windows)]
fn of_system() -> [Option<String>; 2] {
    use windows_sys::Win32::Globalization::{
        GetLocaleInfoEx, LOCALE_SSHORTDATE, LOCALE_SSHORTTIME,
    };
    [LOCALE_SSHORTDATE, LOCALE_SSHORTTIME].map(|what| {
        let mut text = [0u16; 80];
        // SAFETY: a null name stands for the locale of the user, and the length is that of
        // the buffer. The result counts the zero at the end.
        let length = unsafe {
            GetLocaleInfoEx(std::ptr::null(), what, text.as_mut_ptr(), text.len() as i32)
        };
        let length = usize::try_from(length).ok()?.checked_sub(1)?;
        String::from_utf16(text.get(..length)?).ok()
    })
}

#[cfg(not(windows))]
fn of_system() -> [Option<String>; 2] {
    [None, None]
}

/// A form with all four digits of the year, since a date of birth must be clear.
pub fn full_year(picture: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut last = ' ';
    for c in picture.chars() {
        if c == '\'' {
            quoted = !quoted;
        }
        if c == 'y' && !quoted {
            if last != 'y' {
                out += "yyyy";
            }
        } else {
            out.push(c);
        }
        last = if quoted { ' ' } else { c };
    }
    out
}

/// Writes a time in a form of Windows. Letters in quotation marks are text.
fn write(form: &str, at: &NaiveDateTime) -> String {
    let mut out = String::new();
    let mut letters = form.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter == '\'' {
            out.extend(letters.by_ref().take_while(|c| *c != '\''));
            continue;
        }
        let mut n = 1;
        while letters.next_if_eq(&letter).is_some() {
            n += 1;
        }
        let two = |v: u32| match n {
            1 => v.to_string(),
            _ => format!("{v:02}"),
        };
        out += &match letter {
            'd' if n <= 2 => two(at.day()),
            'd' if n == 3 => at.format("%a").to_string(),
            'd' => at.format("%A").to_string(),
            'M' if n <= 2 => two(at.month()),
            'M' if n == 3 => at.format("%b").to_string(),
            'M' => at.format("%B").to_string(),
            'y' if n <= 2 => format!("{:02}", at.year().rem_euclid(100)),
            'y' => format!("{:04}", at.year()),
            'H' => two(at.hour()),
            'h' => two(at.hour12().1),
            'm' => two(at.minute()),
            's' => two(at.second()),
            't' => if at.hour12().0 { "PM" } else { "AM" }.into(),
            'g' => String::new(),
            other => String::from(other).repeat(n),
        };
    }
    out.trim().to_owned()
}

fn day_of(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..8)?, "%Y%m%d").ok()
}

fn time_of(value: &str) -> Option<NaiveTime> {
    let part = |range: std::ops::Range<usize>| value.get(range)?.parse().ok();
    NaiveTime::from_hms_opt(part(0..2)?, part(2..4)?, part(4..6).unwrap_or(0))
}

/// `YYYYMMDD`; anything else as it is.
pub fn day(value: &str) -> String {
    match day_of(value) {
        Some(day) => write(date_form(), &day.into()),
        None => value.to_owned(),
    }
}

/// In which nobody takes the month for the day: `5 Mar 2026`. Anything else as it is.
pub fn clear(value: &str) -> String {
    match day_of(value) {
        Some(day) => write("d MMM yyyy", &day.into()),
        None => value.to_owned(),
    }
}

/// How a date can be typed, in the form of the system. The day shows what is what.
pub fn example() -> String {
    day("20260131")
}

/// `YYYYMMDD` as it can stand in a field: in the form of the system, when it can be read there.
pub fn in_field(value: &str) -> String {
    let own = day(value);
    match (read(&own), day_of(value)) {
        (Ok(Some(same)), _) if same == value => own,
        (_, Some(day)) => day.format("%Y-%m-%d").to_string(),
        _ => value.to_owned(),
    }
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// `YYYYMMDD` of what somebody has typed: in the order of the system, with the year first, or
/// with the name of the month. None for nothing. Other orders are refused, also when only one
/// reading is possible: the next date would be read the other way around.
pub fn read(text: &str) -> Result<Option<String>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match typed(date_form(), text) {
        Some(day) => Ok(Some(day.format("%Y%m%d").to_string())),
        None => {
            let (own, sure) = (example(), "2026-01-31");
            let also = match own == sure {
                true => String::new(),
                false => format!("{own} or "),
            };
            Err(format!("A date is not complete. Write it as {also}{sure}"))
        }
    }
}

fn typed(form: &str, text: &str) -> Option<NaiveDate> {
    let number = |t: &str| (t.len() <= 4).then(|| t.parse::<u32>().ok()).flatten();
    let date = |year: &str, month: u32, day: &str| {
        // With two digits it could be 1926 or 2026.
        let year = number(year).filter(|_| year.len() == 4)?;
        let day = number(day).filter(|_| day.len() <= 2)?;
        NaiveDate::from_ymd_opt(i32::try_from(year).ok()?, month, day)
    };
    if text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDate::parse_from_str(text, "%Y%m%d").ok();
    }
    let good = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '/' | '-' | ' ' | ',');
    if !text.chars().all(good) {
        return None;
    }
    let parts = text.split(['.', '/', '-', ' ', ',']);
    let parts: Vec<&str> = parts.filter(|p| !p.is_empty()).collect();
    let [a, b, c] = parts[..] else {
        return None;
    };
    let named = |t: &str| {
        let t = t.to_ascii_lowercase();
        let mut months = MONTHS.iter();
        let found = months.position(|m| t.len() >= 3 && m.starts_with(&t))?;
        Some(found as u32 + 1)
    };
    if let Some(at) = parts.iter().position(|p| named(p).is_some()) {
        let month = named(parts[at])?;
        let others = [[b, c], [a, c], [a, b]][at];
        let [year, day] = match others[0].len() {
            4 => others,
            _ => [others[1], others[0]],
        };
        return date(year, month, day);
    }
    if a.len() == 4 {
        return date(a, number(b)?, c);
    }
    let unquoted: String = form.split('\'').step_by(2).collect();
    let mut places = ['y', 'M', 'd'].map(|letter| (unquoted.find(letter), letter));
    if places.iter().any(|p| p.0.is_none()) {
        return None;
    }
    places.sort();
    let of = |letter| {
        let at = places.iter().position(|p| p.1 == letter);
        [a, b, c][at.unwrap_or(0)]
    };
    let month = number(of('M')).filter(|_| of('M').len() <= 2)?;
    date(of('y'), month, of('d'))
}

/// The name of a field for a date, with what was understood of the text in it.
pub fn label(name: &str, text: &str) -> String {
    match read(text) {
        Ok(Some(day)) => format!("{name}: {}", clear(&day)),
        _ => name.to_owned(),
    }
}

fn day_and_time(at: &NaiveDateTime) -> String {
    format!("{} {}", write(date_form(), at), write(&form().time, at))
}

/// `YYYYMMDD` with `HHMMSS`, which may be missing.
pub fn taken(date: &str, time: &str) -> String {
    match day_of(date).zip(time_of(time)) {
        Some((day, time)) => day_and_time(&day.and_time(time)),
        None => day(date),
    }
}

/// As people write it: `14 March 1961`. Anything else as it is.
pub fn long(value: &str) -> String {
    match day_of(value) {
        Some(day) => write("d MMMM yyyy", &day.into()),
        None => value.to_owned(),
    }
}

/// `November 2025`.
pub fn month(value: &str) -> Option<String> {
    Some(write("MMMM yyyy", &day_of(value)?.into()))
}

/// For the time line: `Today`, `Nov 2025`, or with the day when `exact`.
pub fn brief(value: &str, exact: bool) -> String {
    let Some(day) = day_of(value) else {
        return "No date".into();
    };
    if day == chrono::Local::now().date_naive() {
        return "Today".into();
    }
    write(if exact { "d MMM yyyy" } else { "MMM yyyy" }, &day.into())
}

/// For a narrow place: the time of today, the day of this year, or the month.
pub fn short(date: &str, time: &str) -> String {
    let today = chrono::Local::now().date_naive();
    match day_of(date) {
        None => String::new(),
        Some(day) if day == today => match time_of(time) {
            Some(time) => write(&form().time, &day.and_time(time)),
            None => "Today".into(),
        },
        Some(day) if day.year() == today.year() => write("d MMM", &day.into()),
        Some(day) => write("MMM yyyy", &day.into()),
    }
}

/// `Today 09:42`, or `14 March 2024 09:42`.
pub fn at(date: &str, time: &str) -> String {
    let Some(day) = day_of(date) else {
        return date.to_owned();
    };
    let words = if day == chrono::Local::now().date_naive() {
        "Today".to_owned()
    } else {
        long(date)
    };
    match time_of(time) {
        Some(time) => format!("{words} {}", write(&form().time, &day.and_time(time))),
        None => words,
    }
}

/// Days, for places on a line.
pub fn number(value: &str) -> Option<i32> {
    day_of(value).map(|d| d.num_days_from_ce())
}

/// The age in words today, or on another day.
pub fn age_in_words(born: &str, on: Option<&str>) -> Option<String> {
    let on = match on {
        Some(day) => day_of(day)?,
        None => chrono::Local::now().date_naive(),
    };
    let age = age_on(day_of(born)?, on)?;
    let words = age.split(' ').collect::<Vec<_>>();
    let words = words.chunks(2).filter_map(|p| {
        let (n, unit) = (*p.first()?, *p.get(1)?);
        let unit = match unit {
            "y" => "year",
            "m" => "month",
            _ => "day",
        };
        Some(format!("{n} {unit}{}", if n == "1" { "" } else { "s" }))
    });
    Some(words.collect::<Vec<_>>().join(" "))
}

/// Local date and time.
pub fn time(seconds: i64) -> String {
    let local = chrono::Local.timestamp_opt(seconds, 0).single();
    local.map_or_else(String::new, |t| day_and_time(&t.naive_local()))
}

/// Seconds since the images were taken, by the clock of this computer.
pub fn since(date: &str, time: &str, now: i64) -> Option<i64> {
    let at = day_of(date)?.and_time(time_of(time)?);
    Some(
        now - chrono::Local
            .from_local_datetime(&at)
            .earliest()?
            .timestamp(),
    )
}

/// `45 y`, below two years `1 y 3 m`, then months and days.
fn age_on(born: NaiveDate, on: NaiveDate) -> Option<String> {
    if on < born {
        return None;
    }
    let mut months = (on.year() - born.year()) * 12 + on.month() as i32 - born.month() as i32;
    months -= i32::from(on.day() < born.day());
    Some(match (months / 12, months % 12) {
        (0, 0) => format!("{} d", (on - born).num_days()),
        (0, m) => format!("{m} m"),
        (1, m) => format!("1 y {m} m"),
        (y, _) => format!("{y} y"),
    })
}

/// The age today, and with it that on the day of the images when it was another one.
pub fn age(born: &str, taken: &str) -> String {
    let today = chrono::Local::now().date_naive();
    ages(born, taken, today)
}

fn ages(born: &str, taken: &str, today: NaiveDate) -> String {
    let Some(born) = day_of(born) else {
        return String::new();
    };
    let now = age_on(born, today);
    let then = day_of(taken).and_then(|t| age_on(born, t));
    match (now, then) {
        (Some(now), Some(then)) if now != then => {
            match (now.strip_suffix(" y"), then.strip_suffix(" y")) {
                (Some(years), Some(_)) => format!("{years}/{then}"),
                _ => format!("{now}/{then}"),
            }
        }
        (now, then) => now.or(then).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_of_windows() {
        let at = day_of("20260305").unwrap().and_hms_opt(15, 7, 9).unwrap();
        for (form, text) in [
            ("M/d/yyyy", "3/5/2026"),
            ("dd.MM.yy", "05.03.26"),
            ("d. MMM yyyy", "5. Mar 2026"),
            ("d 'de' MMMM", "5 de March"),
            ("h:mm tt", "3:07 PM"),
            ("HH:mm", "15:07"),
        ] {
            assert_eq!(write(form, &at), text);
        }
    }

    #[test]
    fn typed_dates_follow_the_order_of_the_system() {
        const US: &str = "M/d/yyyy";
        const DE: &str = "dd.MM.yyyy";
        const ISO: &str = "yyyy-MM-dd";
        for (form, text, date) in [
            (US, "1/2/2026", "20260102"),
            (DE, "1.2.2026", "20260201"),
            (DE, "01/02/2026", "20260201"),
            (US, " 12/31/1959 ", "19591231"),
            // The year in front stands for the same everywhere.
            (US, "2026-02-01", "20260201"),
            (DE, "2026-2-1", "20260201"),
            (DE, "20260201", "20260201"),
            (ISO, "2026/02/01", "20260201"),
            ("d. MMM yyyy", "5. Mar 2026", "20260305"),
            (US, "5 march 2026", "20260305"),
            (US, "Mar 5, 2026", "20260305"),
            (ISO, "2026 Mar 5", "20260305"),
            ("d 'de' M 'de' yyyy", "5/3/2026", "20260305"),
        ] {
            let read = typed(form, text).map(|d| d.format("%Y%m%d").to_string());
            assert_eq!(read.as_deref(), Some(date), "{form} {text}");
        }
        for (form, text) in [
            // Read the other way around it would be a date.
            (US, "31/12/2025"),
            (DE, "12/31/2025"),
            (ISO, "31.12.2025"),
            (US, "1/2/26"),
            (DE, "1.2.59"),
            (US, "2/30/2026"),
            (US, "1/2"),
            (US, "1/2/2026/3"),
            (US, "1/2/20260"),
            (US, "Ma 5 2026"),
            (US, "5 Mar 26"),
            ("d/M", "1/2/2026"),
            (US, "+1/2/2026"),
            (US, "١/2/2026"),
        ] {
            assert_eq!(typed(form, text), None, "{form} {text}");
        }
    }

    #[test]
    fn what_the_list_shows_can_be_typed() {
        for form in [
            "M/d/yyyy",
            "dd.MM.yyyy",
            "d-M-yyyy",
            "yyyy/MM/dd",
            "dd MMM yyyy",
        ] {
            WRITTEN.set(Some(form));
            for date in ["19591231", "20260203", "20261112"] {
                assert_eq!(read(&day(date)), Ok(Some(date.into())), "{form}");
                assert_eq!(read(&clear(date)), Ok(Some(date.into())), "{form}");
            }
            let wrong = read("yesterday").unwrap_err();
            assert!(wrong.contains(&example()) && wrong.contains("2026-01-31"));
            assert_eq!(read(&example()), Ok(Some("20260131".into())));
        }
        WRITTEN.set(Some("M/d/yyyy"));
        assert_eq!(label("From", "2/3/2026"), "From: 3 Feb 2026");
        assert_eq!(
            (label("From", "2/3"), label("From", "")),
            ("From".into(), "From".into())
        );
        WRITTEN.set(None);
        assert_eq!(full_year("dd.MM.yy"), "dd.MM.yyyy");
    }

    #[test]
    fn dates_in_words() {
        assert_eq!(long("19610314"), "14 March 1961");
        assert_eq!((long("1961"), long("")), ("1961".into(), String::new()));
        assert_eq!(month("20251103").as_deref(), Some("November 2025"));
        assert_eq!(brief("20251103", true), "3 Nov 2025");
        assert_eq!(brief("20251103", false), "Nov 2025");
        assert_eq!(brief("", false), "No date");
        let today = chrono::Local::now().format("%Y%m%d").to_string();
        assert_eq!(brief(&today, true), "Today");
        assert_eq!(
            at(&today, "094200"),
            format!("Today {}", short(&today, "0942"))
        );
        assert_eq!(at("20190102", ""), "2 January 2019");
        assert_eq!(short("20190102", "0942"), "Jan 2019");
        let age = |on| age_in_words("19610314", Some(on));
        assert_eq!(age("20260314").as_deref(), Some("65 years"));
        assert_eq!(age("19620415").as_deref(), Some("1 year 1 month"));
        assert_eq!(age("19600101"), None);
        assert_eq!(age_in_words("", None), None);
    }

    #[test]
    fn dates_that_are_incomplete_or_wrong() {
        assert_eq!(day(""), "");
        assert_eq!(day("20261399"), "20261399");
        assert_eq!(day("März 26ß"), "März 26ß");
        assert_eq!(taken("20260305", ""), day("20260305"));
        assert!(taken("20260305", "1507").len() > day("20260305").len());
        assert_eq!(since("20260305", "", 0), None);
    }

    #[test]
    fn ages_as_in_horos() {
        let today = day_of("20260610").unwrap();
        for (born, taken, text) in [
            ("19800611", "20260601", "45 y"),
            ("19800610", "20200101", "46/39 y"),
            ("20250301", "", "1 y 3 m"),
            ("20260501", "20260505", "1 m/4 d"),
            ("20260610", "20260610", "0 d"),
            // Taken before the birth: one of the dates is wrong.
            ("19900101", "19800101", "36 y"),
            ("", "20200101", ""),
        ] {
            assert_eq!(ages(born, taken, today), text, "{born}");
        }
    }
}
