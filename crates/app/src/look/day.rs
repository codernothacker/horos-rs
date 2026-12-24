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
