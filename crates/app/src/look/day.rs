//! Dates as people say them. They come as `YYYYMMDD`, and other text stays as it is.

use chrono::{Datelike, NaiveDate};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn read(date: &str) -> Option<NaiveDate> {
    let digits = date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit());
    NaiveDate::parse_from_str(date, "%Y%m%d")
        .ok()
        .filter(|_| digits)
}

fn month(date: NaiveDate) -> &'static str {
    MONTHS[date.month0() as usize]
}

/// Such as "14 Nov 2025".
pub fn day(date: &str) -> String {
    read(date).map_or_else(
        || date.trim().to_owned(),
        |d| format!("{} {} {}", d.day(), &month(d)[..3], d.year()),
    )
}

/// Such as "14 November 2025", or "Today". Then the date has to stand beside it.
pub fn day_title(date: &str) -> String {
    title(date, chrono::Local::now().date_naive())
}

fn title(date: &str, today: NaiveDate) -> String {
    match read(date) {
        Some(d) if d == today => "Today".into(),
        Some(d) => format!("{} {} {}", d.day(), month(d), d.year()),
        None => date.trim().to_owned(),
    }
}

/// How long before or after the first day the second one is, such as "7 months earlier".
pub fn apart(from: &str, to: &str) -> Option<String> {
    let (from, to) = (read(from)?, read(to)?);
    let (first, last) = (from.min(to), from.max(to));
    let days = (last - first).num_days();
    let mut months = (last.year() - first.year()) * 12 + last.month() as i32 - first.month() as i32;
    if last.day() < first.day() {
        // Not a whole one yet.
        months -= 1;
    }
    let (n, unit) = match days {
        0 => return Some("Same day".into()),
        1..14 => (days, "day"),
        14..60 => (days / 7, "week"),
        _ if months < 24 => (months.into(), "month"),
        _ => ((months / 12).into(), "year"),
    };
    let many = if n == 1 { "" } else { "s" };
    let way = if to < from { "earlier" } else { "later" };
    Some(format!("{n} {unit}{many} {way}"))
}

#[test]
fn how_far_apart_two_days_are() {
    let now = "20260601";
    for (day, wanted) in [
        ("20260601", "Same day"),
        ("20260531", "1 day earlier"),
        ("20260614", "13 days later"),
        ("20260515", "2 weeks earlier"),
        ("20260403", "8 weeks earlier"),
        ("20260402", "1 month earlier"),
        ("20251201", "6 months earlier"),
        ("20251202", "5 months earlier"),
        ("20240701", "23 months earlier"),
        ("20240601", "2 years earlier"),
        ("20230602", "2 years earlier"),
        ("20270601", "12 months later"),
    ] {
        assert_eq!(apart(now, day).as_deref(), Some(wanted), "{day}");
    }
    assert_eq!((apart(now, ""), apart("unknown", now)), (None, None));
}

#[test]
fn days_are_said_without_doubt() {
    let today = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
    assert_eq!(title("20260301", today), "Today");
    assert_eq!(title("20260228", today), "28 February 2026");
    assert_eq!(day("20250514"), "14 May 2025");
    assert_eq!(
        (day(""), day("20251341")),
        (String::new(), "20251341".into())
    );
}
