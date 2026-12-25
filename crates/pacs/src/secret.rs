//! Passwords for other servers.
//!
//! Windows encrypts them for the user who typed them, so a copy of the database is of no use to
//! anybody else. Elsewhere, where the program is only developed, they are never written.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A password. Opened only where it is sent, and in no `Debug` output.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_empty() {
            "None"
        } else {
            "Secret(..)"
        })
    }
}

impl Secret {
    /// `None` when the system cannot keep it.
    pub fn new(password: &str) -> Option<Self> {
        match password {
            "" => Some(Self::default()),
            password => system::seal(password).map(Self),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `None` when it was kept by another user, on another computer or for another run.
    pub(crate) fn open(&self) -> Option<String> {
        match self.is_empty() {
            true => Some(String::new()),
            false => system::open(&self.0),
        }
    }
}

#[cfg(windows)]
mod system {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn blob(bytes: &[u8]) -> Option<CRYPT_INTEGER_BLOB> {
        Some(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len()).ok()?,
            pbData: bytes.as_ptr().cast_mut(),
        })
    }

    /// Copies what Windows has made, and gives it back.
    fn taken(done: i32, out: CRYPT_INTEGER_BLOB) -> Option<Vec<u8>> {
        if done == 0 || out.pbData.is_null() {
            return None;
        }
        // SAFETY: after success this is memory of this length that is ours to free, once.
        unsafe {
            let made = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
            let copy = made.to_vec();
            made.fill(0);
            LocalFree(out.pbData.cast());
            Some(copy)
        }
    }

    pub fn seal(password: &str) -> Option<String> {
        let input = blob(password.as_bytes())?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        // SAFETY: the input lives until the end of the call and is only read; nothing else is
        // passed than an empty place for the result.
        let done = unsafe {
            let ui = CRYPTPROTECT_UI_FORBIDDEN;
            CryptProtectData(&input, null(), null(), null(), null(), ui, &mut out)
        };
        let sealed = taken(done, out)?;
        Some(sealed.iter().map(|b| format!("{b:02x}")).collect())
    }

    pub fn open(sealed: &str) -> Option<String> {
        if !sealed.len().is_multiple_of(2) || !sealed.is_ascii() {
            return None;
        }
        let bytes = (0..sealed.len()).step_by(2);
        let bytes: Vec<u8> = bytes
            .map(|i| u8::from_str_radix(&sealed[i..i + 2], 16).ok())
            .collect::<Option<_>>()?;
        let input = blob(&bytes)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        // SAFETY: as above.
        let done = unsafe {
            let ui = CRYPTPROTECT_UI_FORBIDDEN;
            CryptUnprotectData(&input, null_mut(), null(), null(), null(), ui, &mut out)
        };
        String::from_utf8(taken(done, out)?).ok()
    }
}

#[cfg(not(windows))]
mod system {
    use crate::db::lock;
    use std::sync::Mutex;

    /// For this run. What is stored is only the place in this list.
    static ALL: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn name(at: usize) -> String {
        format!("{}-{at}", std::process::id())
    }

    pub fn seal(password: &str) -> Option<String> {
        let mut all = lock(&ALL);
        all.push(password.to_owned());
        Some(name(all.len() - 1))
    }

    pub fn open(sealed: &str) -> Option<String> {
        let all = lock(&ALL);
        let at = (0..all.len()).find(|at| name(*at) == sealed)?;
        all.get(at).cloned()
    }
}

#[cfg(test)]
#[test]
fn passwords() {
    let secret = Secret::new("open sesame \u{fc}").unwrap();
    assert_eq!(secret.open().as_deref(), Some("open sesame \u{fc}"));
    let stored = serde_json::to_string(&secret).unwrap();
    assert!(!format!("{stored}{secret:?}").contains("sesame"));
    assert!(
        !stored.contains(
            &"sesame"
                .bytes()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        )
    );
    let again: Secret = serde_json::from_str(&stored).unwrap();
    assert_eq!(again.open(), secret.open());
    // Damaged, or from somewhere else.
    for text in ["1", "00", "zz", "0\u{fc}1", "ffffffff"] {
        let other: Secret = serde_json::from_str(&format!("\"{text}\"")).unwrap();
        assert_eq!(other.open(), None, "{text}");
    }
    assert_eq!(Secret::new("").unwrap().open().as_deref(), Some(""));
}
