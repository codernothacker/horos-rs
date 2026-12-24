//! Standardised uptake value, body weight (SUVbw).
//!
//! `SUVbw = activity concentration [Bq/ml] * weight [g] / dose [Bq]`, with the
//! dose decayed to the time the images are decay corrected to.

use dicom_core::Tag;

use crate::attrs::{self, Attr, Obj, items, number, text};
use crate::error::DicomError;

/// Multiply modality values by `factor` to get SUVbw in g/ml.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuvFactor {
    pub factor: f64,
    pub basis: SuvBasis,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SuvBasis {
    /// From Bq/ml, body weight and dose.
    Dose {
        /// Seconds of decay from injection to the reference time. Zero when the
        /// images are corrected to the time of administration.
        decay_seconds: f64,
        decayed_dose_bq: f64,
    },
    /// The Philips private SUV scale factor (7053,xx00), for images in counts.
    PhilipsScaleFactor,
    /// The images already hold SUVbw.
    AlreadySuv,
}

/// Why SUVbw cannot be computed. Nothing is ever assumed in place of a
/// missing input.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SuvError {
    #[error("missing {0}")]
    Missing(&'static str),
    #[error("{name} is not usable: {value}")]
    Invalid { name: &'static str, value: String },
    #[error("units {0} cannot be converted to SUVbw")]
    UnsupportedUnits(String),
    #[error("decay correction {0} cannot be converted to SUVbw")]
    UnsupportedDecayCorrection(String),
    /// Series Time was rewritten, for example by post-processing, so it is not
    /// the scan start. Use [`crate::DicomFile::suv_factor_at`] with the earliest
    /// acquisition time in the series.
    #[error("the series starts after the acquisition, so the decay reference time is unknown")]
    SeriesAfterAcquisition,
    #[error("the injection is after the scan")]
    InjectionAfterScan,
    #[error("the injection is {half_lives:.1} half-lives before the scan, which is not plausible")]
    ImplausibleInjectionTime { half_lives: f64 },
}

/// Decay past this leaves under a thousandth of the dose. It nearly always
/// means that the two clocks or dates disagree.
const MAX_HALF_LIVES: f64 = 10.0;
const DAY: f64 = 86_400.0;

/// Seconds on the calendar of the scanner, from 1970-01-01 00:00 local time.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct LocalTime(f64);

impl LocalTime {
    /// From DICOM DA (`YYYYMMDD`) and TM (`HH[MM[SS[.F]]]`) values.
    pub fn from_da_tm(date: &str, time: &str) -> Option<Self> {
        Some(Self(parse_da(date)? + parse_tm(time)?))
    }

    /// The time in seconds, for comparing and ordering.
    pub fn seconds(self) -> f64 {
        self.0
    }
}

/// `YYYY-MM-DD HH:MM:SS`, without fractions of the second.
impl std::fmt::Display for LocalTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let day = (self.0 / DAY).floor();
        let seconds = (self.0 - day * DAY) as u32;
        // The reverse of `parse_da`, with years that start in March, in eras of 400 years.
        let days = day as i64 + 719_468;
        let (era, days) = (days.div_euclid(146_097), days.rem_euclid(146_097));
        let year = (days - days / 1460 + days / 36_524 - days / 146_096) / 365;
        let days = days - (365 * year + year / 4 - year / 100);
        let month = (5 * days + 2) / 153;
        let d = days - (153 * month + 2) / 5 + 1;
        let m = if month < 10 { month + 3 } else { month - 9 };
        let y = era * 400 + year + i64::from(m <= 2);
        let [hour, minute, second] = [seconds / 3600, seconds / 60 % 60, seconds % 60];
        write!(f, "{y:04}-{m:02}-{d:02} {hour:02}:{minute:02}:{second:02}")
    }
}

fn digits(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn parse_da(s: &str) -> Option<f64> {
    let compact: String;
    let s = match s.trim() {
        // ACR-NEMA form
        s if s.len() == 10 && s.as_bytes()[4] == b'.' && s.as_bytes()[7] == b'.' => {
            compact = s.replace('.', "");
            &compact
        }
        s => s,
    };
    if s.len() != 8 || !s.is_ascii() {
        return None;
    }
    let (y, m, d) = (digits(&s[..4])?, digits(&s[4..6])?, digits(&s[6..])?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        1..=12 => 31,
        _ => return None,
    };
    if d == 0 || d > days {
        return None;
    }
    // Days from the civil calendar, with years starting in March.
    let (y, m, d) = (i64::from(y), i64::from(m), i64::from(d));
    let y = if m <= 2 { y - 1 } else { y };
    let day_of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + day_of_year;
    Some((days - 719_468) as f64 * DAY)
}

fn parse_tm(s: &str) -> Option<f64> {
    let compact: String;
    let s = match s.trim() {
        s if s.contains(':') => {
            compact = s.replace(':', "");
            &compact
        }
        s => s,
    };
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    if !whole.is_ascii() || !matches!(whole.len(), 2 | 4 | 6) {
        return None;
    }
    let part = |i: usize| whole.get(i..i + 2).map_or(Some(0), digits);
    let (h, m, s) = (part(0)?, part(2)?, part(4)?);
    if h > 23 || m > 59 || s > 60 {
        return None;
    }
    let fraction = match fraction {
        "" => 0.0,
        f => f64::from(digits(f.get(..f.len().min(6))?)?) / 10f64.powi(f.len().min(6) as i32),
    };
    Some(f64::from(h * 3600 + m * 60 + s) + fraction)
}

/// `&ZZXX` to seconds.
fn parse_offset(s: &str) -> Option<f64> {
    let sign = match s.as_bytes().first()? {
        b'+' => 1.0,
        b'-' => -1.0,
        _ => return None,
    };
    let hhmm = s.get(1..).filter(|v| v.len() == 4)?;
    let (h, m) = (digits(hhmm.get(..2)?)?, digits(hhmm.get(2..)?)?);
    Some(sign * f64::from(h * 3600 + m * 60))
}

/// A DT value in the time zone of the other times in the data set.
fn parse_dt(s: &str, zone: Option<f64>) -> Option<LocalTime> {
    let s = s.trim();
    let (clock, offset) = match s.rfind(['+', '-']) {
        Some(i) => (s.get(..i)?, Some(parse_offset(s.get(i..)?)?)),
        None => (s, None),
    };
    let time = parse_da(clock.get(..8)?)? + parse_tm(clock.get(8..)?)?;
    // Without a zone for the data set there is nothing to convert to, and the
    // clock time is taken as it is.
    Some(LocalTime(match (offset, zone) {
        (Some(offset), Some(zone)) => time - offset + zone,
        _ => time,
    }))
}

fn positive(obj: &Obj, a: Attr) -> Result<f64, SuvError> {
    match number(obj, a) {
        Ok(None) => Err(SuvError::Missing(a.1)),
        Ok(Some(v)) if v > 0.0 => Ok(v),
        Ok(Some(v)) => Err(SuvError::Invalid {
            name: a.1,
            value: v.to_string(),
        }),
        Err(DicomError::Invalid { value, .. }) => Err(SuvError::Invalid { name: a.1, value }),
        Err(e) => Err(SuvError::Invalid {
            name: a.1,
            value: e.to_string(),
        }),
    }
}

fn need(obj: &Obj, a: Attr) -> Result<String, SuvError> {
    text(obj, a).ok_or(SuvError::Missing(a.1))
}

fn date_time(obj: &Obj, date: Attr, time: Attr) -> Result<LocalTime, SuvError> {
    let (d, t) = (need(obj, date)?, need(obj, time)?);
    let day = parse_da(&d).ok_or(SuvError::Invalid {
        name: date.1,
        value: d,
    })?;
    let clock = parse_tm(&t).ok_or(SuvError::Invalid {
        name: time.1,
        value: t,
    })?;
    Ok(LocalTime(day + clock))
}

fn zone(obj: &Obj) -> Option<f64> {
    text(obj, attrs::TIMEZONE_OFFSET).and_then(|s| parse_offset(&s))
}

pub(crate) fn acquisition_time(obj: &Obj) -> Result<LocalTime, SuvError> {
    if let Some(v) = text(obj, attrs::ACQUISITION_DATE_TIME) {
        return parse_dt(&v, zone(obj)).ok_or(SuvError::Invalid {
            name: attrs::ACQUISITION_DATE_TIME.1,
            value: v,
        });
    }
    date_time(obj, attrs::ACQUISITION_DATE, attrs::ACQUISITION_TIME)
}

fn injection_time(obj: &Obj, drug: &Obj, reference: LocalTime) -> Result<LocalTime, SuvError> {
    if let Some(v) = text(drug, attrs::RADIOPHARMACEUTICAL_START_DATE_TIME) {
        let t = parse_dt(&v, zone(obj)).ok_or(SuvError::Invalid {
            name: attrs::RADIOPHARMACEUTICAL_START_DATE_TIME.1,
            value: v,
        })?;
        return if t <= reference {
            Ok(t)
        } else {
            Err(SuvError::InjectionAfterScan)
        };
    }
    let a = attrs::RADIOPHARMACEUTICAL_START_TIME;
    let v = need(drug, a)?;
    let clock = parse_tm(&v).ok_or(SuvError::Invalid {
        name: a.1,
        value: v,
    })?;
    // Only a time of day: the last time the clock showed it before the scan.
    let midnight = (reference.0 / DAY).floor() * DAY;
    let same_day = midnight + clock;
    Ok(LocalTime(if same_day <= reference.0 {
        same_day
    } else {
        same_day - DAY
    }))
}

fn philips_factor(obj: &Obj) -> Option<f64> {
    let block = (0x10..=0xFFu16).find(|block| {
        text(obj, Attr(Tag(0x7053, *block), "PrivateCreator")).as_deref()
            == Some("Philips PET Private Group")
    })?;
    // Private VRs are often lost, which leaves the text as bytes.
    let element = obj.get(Tag(0x7053, block << 8))?;
    let value = element.to_float64().ok().or_else(|| {
        let bytes = element.to_bytes().ok()?;
        let s = std::str::from_utf8(&bytes).ok()?;
        s.trim_matches(['\0', ' ']).parse().ok()
    })?;
    (value.is_finite() && value > 0.0).then_some(value)
}

pub(crate) fn factor(obj: &Obj, reference: Option<LocalTime>) -> Result<SuvFactor, SuvError> {
    match need(obj, attrs::UNITS)?.as_str() {
        "BQML" => {}
        "CNTS" => {
            return Ok(SuvFactor {
                factor: philips_factor(obj).ok_or(SuvError::Missing("Philips SUV scale factor"))?,
                basis: SuvBasis::PhilipsScaleFactor,
            });
        }
        "GML" => {
            // PS3.3 C.8.9.1: SUV Type absent means body weight.
            return match text(obj, attrs::SUV_TYPE).as_deref() {
                None | Some("BW") => Ok(SuvFactor {
                    factor: 1.0,
                    basis: SuvBasis::AlreadySuv,
                }),
                Some(other) => Err(SuvError::UnsupportedUnits(format!("GML ({other})"))),
            };
        }
        other => return Err(SuvError::UnsupportedUnits(other.to_owned())),
    }
    let correction = need(obj, attrs::DECAY_CORRECTION)?;
    let drug = items(obj, attrs::RADIOPHARMACEUTICAL)
        .first()
        .ok_or(SuvError::Missing(attrs::RADIOPHARMACEUTICAL.1))?;
    let weight_kg = positive(obj, attrs::PATIENT_WEIGHT)?;
    let dose = positive(drug, attrs::RADIONUCLIDE_TOTAL_DOSE)?;
    let (decay_seconds, decayed) = match correction.as_str() {
        "ADMIN" => (0.0, dose),
        "START" => {
            let half_life = positive(drug, attrs::RADIONUCLIDE_HALF_LIFE)?;
            let reference = match reference {
                Some(t) => t,
                None => {
                    let series = date_time(obj, attrs::SERIES_DATE, attrs::SERIES_TIME)?;
                    if series > acquisition_time(obj)? {
                        return Err(SuvError::SeriesAfterAcquisition);
                    }
                    series
                }
            };
            let elapsed = reference.0 - injection_time(obj, drug, reference)?.0;
            let half_lives = elapsed / half_life;
            if half_lives > MAX_HALF_LIVES {
                return Err(SuvError::ImplausibleInjectionTime { half_lives });
            }
            (elapsed, dose * (-half_lives).exp2())
        }
        // NONE leaves decay during and between frames in the values.
        other => return Err(SuvError::UnsupportedDecayCorrection(other.to_owned())),
    };
    Ok(SuvFactor {
        factor: weight_kg * 1000.0 / decayed,
        basis: SuvBasis::Dose {
            decay_seconds,
            decayed_dose_bq: decayed,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_times() {
        assert_eq!(parse_da("19700101"), Some(0.0));
        assert_eq!(parse_da("20000301"), Some(11_017.0 * DAY));
        assert_eq!(parse_da("2000.03.01"), parse_da("20000301"));
        assert_eq!(parse_da("20230229"), None);
        assert_eq!(parse_da("2023é01"), None);
        assert_eq!(parse_tm("0102"), Some(3720.0));
        assert_eq!(parse_tm("010203.5"), Some(3723.5));
        assert_eq!(parse_tm("240000"), None);
        assert_eq!(parse_tm("1"), None);
        let t = parse_dt("20240101120000+0200", Some(3600.0)).unwrap();
        assert_eq!(t, LocalTime::from_da_tm("20240101", "110000").unwrap());
        let t = parse_dt("20240101120000.25", None).unwrap();
        assert_eq!(t, LocalTime::from_da_tm("20240101", "120000.25").unwrap());
        for (day, time, shown) in [
            ("20240229", "142125.9", "2024-02-29 14:21:25"),
            ("20240301", "00", "2024-03-01 00:00:00"),
            ("19991231", "235959", "1999-12-31 23:59:59"),
            ("20000101", "0759", "2000-01-01 07:59:00"),
            ("19691130", "0601", "1969-11-30 06:01:00"),
        ] {
            assert_eq!(LocalTime::from_da_tm(day, time).unwrap().to_string(), shown);
        }
        assert!(parse_dt("", None).is_none() && parse_dt("-", None).is_none());
    }
}
