//! Checks and shifts of DICOM dates and times.

/// Days from 1970-01-01 in the Gregorian calendar.
fn to_days(year: i64, month: i64, day: i64) -> i64 {
    // Years start in March, so the leap day comes last.
    let y = year - i64::from(month <= 2);
    let m = (month + 9) % 12;
    let day_of_year = (153 * m + 2) / 5 + day - 1;
    y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + day_of_year - 719_468
}

fn from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let m = (5 * doy + 2) / 153;
    let day = doy - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn number(digits: &str) -> Option<i64> {
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())?
}

/// Year, month and day, and how many digits were given (4, 6 or 8).
fn parse_date(text: &str) -> Option<(i64, i64, i64, usize)> {
    if !matches!(text.len(), 4 | 6 | 8) {
        return None;
    }
    let part = |r| text.get(r).map_or(Some(1), number);
    let (year, month, day) = (number(text.get(..4)?)?, part(4..6)?, part(6..8)?);
    let real = (1..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && from_days(to_days(year, month, day)) == (year, month, day);
    real.then_some((year, month, day, text.len()))
}

/// Date part, then time with fraction and time zone.
fn split_date_time(text: &str) -> Option<(&str, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    text.split_at_checked(digits.min(8))
}

pub(crate) fn is_date(text: &str) -> bool {
    text.len() == 8 && parse_date(text).is_some() || old_date(text).is_some()
}

/// The form `YYYY.MM.DD` of ACR-NEMA, without its dots.
fn old_date(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let dotted = b.len() == 10 && b[4] == b'.' && b[7] == b'.';
    let plain = dotted.then(|| text.replace('.', ""))?;
    parse_date(&plain).map(|_| plain)
}

pub(crate) fn is_time(text: &str) -> bool {
    let plain = match text.as_bytes() {
        [_, _, b':', _, _, b':', ..] => text.replacen(':', "", 2),
        _ => text.to_owned(),
    };
    let (whole, fraction) = plain.split_once('.').unwrap_or((&plain, "0"));
    matches!(whole.len(), 2 | 4 | 6)
        && number(whole).is_some()
        && [(0..2, 23), (2..4, 59), (4..6, 60)]
            .into_iter()
            .all(|(r, max)| whole.get(r).and_then(number).is_none_or(|v| v <= max))
        && matches!(fraction.len(), 1..=6)
        && number(fraction).is_some()
}

pub(crate) fn is_date_time(text: &str) -> bool {
    let Some((date, rest)) = split_date_time(text) else {
        return false;
    };
    let (time, zone) = match rest.find(['+', '-']) {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    parse_date(date).is_some()
        && (time.is_empty() || date.len() == 8 && is_time(time))
        && (zone.is_empty() || zone.len() == 5 && number(&zone[1..]).is_some())
}

/// Shift a DA value.
pub(crate) fn shift_date(text: &str, days: i64) -> Option<String> {
    let old = old_date(text);
    let text = old.as_deref().unwrap_or(text);
    (text.len() == 8).then(|| shift(text, days))?
}

/// Shift a DT value. The time, its fraction and the time zone stay.
pub(crate) fn shift_date_time(text: &str, days: i64) -> Option<String> {
    let (date, rest) = split_date_time(text).filter(|_| is_date_time(text))?;
    shift(date, days).map(|d| d + rest)
}

fn shift(date: &str, days: i64) -> Option<String> {
    let (year, month, day, digits) = parse_date(date)?;
    let (y, m, d) = from_days(to_days(year, month, day) + days);
    let mut out = (1..=9999)
        .contains(&y)
        .then(|| format!("{y:04}{m:02}{d:02}"))?;
    out.truncate(digits);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifts_over_leap_days_and_years() {
        // Expected values from Python's datetime.
        for (from, days, to) in [
            ("20240301", -1, "20240229"),
            ("20230301", -1, "20230228"),
            ("20000229", 366, "20010301"),
            ("19000301", -1, "19000228"),
            ("20240115", -3650, "20140117"),
            ("19700101", 0, "19700101"),
        ] {
            assert_eq!(shift_date(from, days).as_deref(), Some(to), "{from} {days}");
        }
        assert_eq!(shift_date("2024.03.01", -1).as_deref(), Some("20240229"));
        assert_eq!(shift_date("00010101", -1), None);
        assert_eq!(shift_date("20230229", 1), None);
        assert_eq!(shift_date("202301é", 1), None);
    }

    #[test]
    fn date_times_keep_time_zone_and_precision() {
        let shifted = |t| shift_date_time(t, -31);
        assert_eq!(
            shifted("20240131235959.123456+0100").as_deref(),
            Some("20231231235959.123456+0100")
        );
        assert_eq!(shifted("2024").as_deref(), Some("2023"));
        assert_eq!(shifted("202402").as_deref(), Some("202401"));
        assert_eq!(shifted("20240131 Smith"), None);
        assert_eq!(shifted("2024+Doe1"), None);
    }

    #[test]
    fn times() {
        for good in ["12", "1230", "123059", "123059.1", "12:30:59", "235960"] {
            assert!(is_time(good), "{good}");
        }
        for bad in ["", "1", "24", "1260", "1230x", "123059.", "123059.1234567"] {
            assert!(!is_time(bad), "{bad}");
        }
    }
}
