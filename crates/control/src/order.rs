//! The things that can be asked for, under the names of Horos.

use std::fmt;

/// Beginnings of addresses: ours, and those that programs for Horos and OsiriX use.
pub const SCHEMES: [&str; 3] = ["dicom-viewer", "horos", "osirix"];
/// Of an address, and of one value. No value of DICOM that is searched for is longer.
pub const LONGEST: usize = 2048;
const LONGEST_VALUE: usize = 256;

/// At least one value of each order is not empty, and all that are there have to fit.
#[derive(Clone, PartialEq, Eq)]
pub enum Order {
    Study {
        patient_id: String,
        study_id: String,
        study_uid: String,
        accession_number: String,
    },
    Series {
        patient_id: String,
        series_uid: String,
    },
    /// All studies with this name or number of a patient, in the list.
    Patient { name: String, id: String },
}

impl fmt::Debug for Order {
    /// Without the values.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Study { .. } => "Study(..)",
            Self::Series { .. } => "Series(..)",
            Self::Patient { .. } => "Patient(..)",
        })
    }
}

/// Why something is not an order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrong {
    /// Not one of ours at all, or damaged.
    Form,
    /// Something that is not offered here.
    Method,
    /// A value is missing, too long or not known.
    Values,
}

/// A name that is not known makes the whole order wrong: leaving it out could show something
/// else than was meant.
pub(crate) fn order(method: &str, values: &[(String, String)]) -> Result<Order, Wrong> {
    let known: &[&str] = match method {
        "DisplayStudy" => &[
            "PatientID",
            "StudyID",
            "StudyInstanceUID",
            "AccessionNumber",
        ],
        "DisplaySeries" => &["PatientID", "SeriesInstanceUID"],
        "DisplayStudyListByPatientName" => &["PatientName"],
        "DisplayStudyListByPatientId" => &["PatientID"],
        _ => return Err(Wrong::Method),
    };
    let mut found = vec![None; known.len()];
    for (name, value) in values {
        let at = known.iter().position(|k| k.eq_ignore_ascii_case(name));
        let value = value.trim();
        let good = value.len() <= LONGEST_VALUE && !value.chars().any(char::is_control);
        match at {
            Some(at) if good && found[at].is_none() => found[at] = Some(value.to_owned()),
            _ => return Err(Wrong::Values),
        }
    }
    let mut take = |name: &str| {
        let at = known.iter().position(|k| *k == name);
        at.and_then(|at| found[at].take()).unwrap_or_default()
    };
    let is_uid = |uid: &str| {
        let good = |b: u8| b.is_ascii_digit() || b == b'.';
        uid.is_empty() || (uid.len() <= 64 && uid.bytes().all(good))
    };
    let order = match method {
        "DisplayStudy" => Order::Study {
            patient_id: take("PatientID"),
            study_id: take("StudyID"),
            study_uid: take("StudyInstanceUID"),
            accession_number: take("AccessionNumber"),
        },
        "DisplaySeries" => Order::Series {
            patient_id: take("PatientID"),
            series_uid: take("SeriesInstanceUID"),
        },
        _ => Order::Patient {
            name: take("PatientName"),
            id: take("PatientID"),
        },
    };
    let good = match &order {
        // The number of a patient alone does not say which study.
        Order::Study {
            study_id,
            study_uid,
            accession_number,
            ..
        } => {
            is_uid(study_uid)
                && [study_id, study_uid, accession_number]
                    .iter()
                    .any(|v| !v.is_empty())
        }
        // As in Horos, the patient has to be named: the library is not searched by series.
        Order::Series {
            patient_id,
            series_uid,
        } => is_uid(series_uid) && !series_uid.is_empty() && !patient_id.is_empty(),
        Order::Patient { name, id } => !name.is_empty() || !id.is_empty(),
    };
    match good {
        true => Ok(order),
        false => Err(Wrong::Values),
    }
}

/// Reads an address as Windows gives it to the program. Horos takes the method and its values
/// from the query, and so it is here: `horos://?methodName=DisplayStudy&PatientID=1&StudyID=2`.
pub fn address(text: &str) -> Result<Order, Wrong> {
    let text = text.trim();
    if text.len() > LONGEST || text.chars().any(char::is_control) {
        return Err(Wrong::Form);
    }
    let (scheme, rest) = text.split_once(':').ok_or(Wrong::Form)?;
    if !SCHEMES.iter().any(|s| s.eq_ignore_ascii_case(scheme)) {
        return Err(Wrong::Form);
    }
    let (place, query) = rest.split_once('?').ok_or(Wrong::Form)?;
    // Browsers may put slashes there. Anything else would mean something that is not known.
    if !place.bytes().all(|b| b == b'/') || place.len() > 3 {
        return Err(Wrong::Form);
    }
    let query = query.split('#').next().unwrap_or_default();
    let mut values = Vec::new();
    let mut method = None;
    for (name, value) in form_urlencoded::parse(query.as_bytes()).take(17) {
        if name.eq_ignore_ascii_case("methodName") {
            if method.replace(value.into_owned()).is_some() {
                return Err(Wrong::Form);
            }
        } else {
            values.push((name.into_owned(), value.into_owned()));
        }
    }
    order(&method.ok_or(Wrong::Method)?, &values)
}
