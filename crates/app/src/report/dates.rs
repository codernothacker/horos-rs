//! Dates as the user has chosen them in Windows, for the screens and for the document.

use viewer_report::{DateFormat, Day};

pub fn format() -> DateFormat {
    DateFormat { short, long }
}

/// Of a date as in DICOM. Another text stays as it is.
pub fn of(value: &str) -> String {
    Day::parse(value).map_or_else(|| value.to_owned(), short)
}

pub fn today() -> Option<Day> {
    use chrono::Datelike;
    let t = chrono::Local::now();
    Day::new(t.year().try_into().ok()?, t.month() as u8, t.day() as u8)
}

/// Seconds since 1970, with the time of the day.
pub fn moment(seconds: u64) -> String {
    use chrono::{Datelike, TimeZone};
    let time = i64::try_from(seconds).ok();
    let time = time.and_then(|t| chrono::Local.timestamp_opt(t, 0).single());
    time.map_or_else(String::new, |t| {
        let year = t.year().try_into().unwrap_or_default();
        let day = Day::new(year, t.month() as u8, t.day() as u8);
        format!(
            "{} {}",
            day.map_or_else(String::new, short),
            t.format("%H:%M")
        )
    })
}

#[cfg(windows)]
fn short(day: Day) -> String {
    windows::write(day, false).unwrap_or_else(|| day.short())
}

#[cfg(windows)]
fn long(day: Day) -> String {
    windows::write(day, true).unwrap_or_else(|| day.long())
}

#[cfg(not(windows))]
use viewer_report::Day as Plain;

#[cfg(not(windows))]
fn short(day: Plain) -> String {
    day.short()
}

#[cfg(not(windows))]
fn long(day: Plain) -> String {
    day.long()
}

/// With all four digits of the year, since a date of birth must be clear.
#[cfg_attr(not(windows), allow(dead_code))]
fn full_year(picture: &str) -> String {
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

#[cfg(windows)]
mod windows {
    use viewer_report::Day;
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::Globalization::{
        GetDateFormatEx, GetLocaleInfoEx, LOCALE_SLONGDATE, LOCALE_SSHORTDATE,
    };

    /// `None` when Windows does not know, for example for a day before 1601.
    pub fn write(day: Day, long: bool) -> Option<String> {
        let null = std::ptr::null();
        let kind = if long {
            LOCALE_SLONGDATE
        } else {
            LOCALE_SSHORTDATE
        };
        let mut text = [0u16; 128];
        let room = text.len() as i32;
        // SAFETY: the buffer has this size. Without a name it is the format of the user.
        let count = unsafe { GetLocaleInfoEx(null, kind, text.as_mut_ptr(), room) };
        let picture = super::full_year(&string(&text, count)?);
        let picture: Vec<u16> = picture.encode_utf16().chain([0]).collect();
        let (year, month, number) = day.parts();
        let time = SYSTEMTIME {
            wYear: year,
            wMonth: month.into(),
            wDay: number.into(),
            ..Default::default()
        };
        let mut text = [0u16; 128];
        // SAFETY: the time and the picture live until the call is over, and the picture ends
        // with zero. The buffer has the size that is said.
        let count = unsafe {
            GetDateFormatEx(
                null,
                0,
                &time,
                picture.as_ptr(),
                text.as_mut_ptr(),
                room,
                null,
            )
        };
        string(&text, count)
    }

    /// `count` includes the zero at the end, and is 0 after an error.
    fn string(text: &[u16], count: i32) -> Option<String> {
        let count = usize::try_from(count).ok()?.checked_sub(1)?;
        String::from_utf16(text.get(..count)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_have_the_whole_year() {
        for (picture, full) in [
            ("dd.MM.yy", "dd.MM.yyyy"),
            ("M/d/yyyy", "M/d/yyyy"),
            ("d/M/y", "d/M/yyyy"),
            ("d 'yy' MMMM yyyy", "d 'yy' MMMM yyyy"),
        ] {
            assert_eq!(full_year(picture), full);
        }
        let text = of("19650103");
        assert!(text.contains("1965") && text.contains('3'), "{text}");
        assert_eq!(of("unknown"), "unknown");
        assert!(moment(1_790_000_000).contains("2026"));
        let day = Day::new(2026, 12, 24).unwrap();
        assert!(long(day).contains("2026") && long(day).contains("24"));
    }
}
