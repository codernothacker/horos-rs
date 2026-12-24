//! What the originals were replaced with. This is identifying data.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::error::{Error, Result};

const HEADER: &str = "viewer-deid mapping 1. IDENTIFYING DATA: links copies to patients.";
pub(crate) const MAX_SHIFT_DAYS: i64 = 3650;

#[derive(Clone, Debug)]
pub(crate) struct Patient {
    /// Stands for both the ID and the name.
    pub pseudonym: String,
    /// Negative: dates move back.
    pub shift_days: i64,
}

#[derive(Default)]
pub(crate) struct Mapping {
    uids: HashMap<Vec<u8>, String>,
    patients: HashMap<Vec<u8>, Patient>,
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(bytes)
}

/// A UID from a random (version 4) UUID, PS3.5 B.2.
pub(crate) fn new_uid() -> Result<String> {
    let mut b: [u8; 16] = random()?;
    b[6] = b[6] & 0x0F | 0x40;
    b[8] = b[8] & 0x3F | 0x80;
    Ok(format!("2.25.{}", u128::from_be_bytes(b)))
}

fn new_patient() -> Result<Patient> {
    // No I, L, O or U, which are easily misread or form words.
    const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let code: [u8; 10] = random()?;
    let code = code.map(|b| char::from(LETTERS[usize::from(b % 32)]));
    let days = u64::from_le_bytes(random()?) % MAX_SHIFT_DAYS as u64;
    Ok(Patient {
        pseudonym: format!("DEID-{}", String::from_iter(code)),
        shift_days: -1 - days as i64,
    })
}

impl Mapping {
    pub fn uid(&mut self, original: &[u8]) -> Result<String> {
        if let Some(new) = self.uids.get(original) {
            return Ok(new.clone());
        }
        let new = new_uid()?;
        self.uids.insert(original.to_vec(), new.clone());
        Ok(new)
    }

    pub fn patient(&mut self, key: Vec<u8>) -> Result<Patient> {
        if let Some(known) = self.patients.get(&key) {
            return Ok(known.clone());
        }
        let new = new_patient()?;
        self.patients.insert(key, new.clone());
        Ok(new)
    }

    pub fn is_pseudonym(&self, value: &[u8]) -> bool {
        let mut patients = self.patients.values();
        patients.any(|p| p.pseudonym.as_bytes() == value)
    }

    /// One line per entry; originals in hexadecimal because their encoding is
    /// not known.
    pub fn to_text(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for (original, new) in &self.uids {
            lines.push(format!("uid\t{}\t{new}", hex(original)));
        }
        for (key, p) in &self.patients {
            lines.push(format!(
                "patient\t{}\t{}\t{}",
                hex(key),
                p.pseudonym,
                p.shift_days
            ));
        }
        lines.sort();
        lines.insert(0, HEADER.to_owned());
        lines.join("\n") + "\n"
    }

    pub fn from_text(text: &str) -> Result<Self> {
        let mut out = Self::default();
        let mut lines = text.lines().enumerate();
        if lines.next().map(|(_, l)| l) != Some(HEADER) {
            return Err(Error::Mapping { line: 1 });
        }
        for (i, line) in lines {
            let fields: Vec<&str> = line.split('\t').collect();
            out.add(&fields).ok_or(Error::Mapping { line: i + 1 })?;
        }
        Ok(out)
    }

    fn add(&mut self, fields: &[&str]) -> Option<()> {
        match fields {
            ["uid", original, new] => {
                let digits = new.strip_prefix("2.25.")?;
                digits.parse::<u128>().ok()?;
                self.uids.insert(unhex(original)?, (*new).to_owned());
            }
            ["patient", key, pseudonym, days] => {
                let code = pseudonym.strip_prefix("DEID-")?;
                let plain = code.len() == 10 && code.bytes().all(|b| b.is_ascii_alphanumeric());
                let shift_days = days.parse().ok()?;
                if !plain || !(-MAX_SHIFT_DAYS..0).contains(&shift_days) {
                    return None;
                }
                let patient = Patient {
                    pseudonym: (*pseudonym).to_owned(),
                    shift_days,
                };
                self.patients.insert(unhex(key)?, patient);
            }
            _ => return None,
        }
        Some(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let nibble = |b: &u8| char::from(*b).to_digit(16);
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|[a, b]| Some((nibble(a)? * 16 + nibble(b)?) as u8))
        .collect()
}
