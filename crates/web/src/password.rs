//! Passwords, stored as Argon2id with a salt of their own.

use argon2::{Algorithm, Argon2, Params, Version};
use subtle::ConstantTimeEq;

use crate::error::{Error, Result};

/// KiB, and passes over them. More than what OWASP asks for at least (19 MiB, 2 passes), and
/// a fraction of a second. Stored with each password, so that it can be raised.
const COST: (u32, u32) = if cfg!(test) { (64, 1) } else { (64 * 1024, 3) };
/// What a file may ask for, should somebody have changed it.
const MOST: (u32, u32) = (1024 * 1024, 20);

pub const SHORTEST: usize = 12;
pub const LONGEST: usize = 256;

#[derive(Clone)]
pub(crate) struct Stored {
    pub salt: Vec<u8>,
    pub hash: Vec<u8>,
    pub memory: u32,
    pub passes: u32,
}

fn hash(password: &str, salt: &[u8], (memory, passes): (u32, u32)) -> Option<[u8; 32]> {
    if memory > MOST.0 || passes > MOST.1 {
        return None;
    }
    let params = Params::new(memory, passes, 1, Some(32)).ok()?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = [0; 32];
    let done = argon.hash_password_into(password.as_bytes(), salt, &mut out);
    done.ok().map(|()| out)
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|_| Error::Random)?;
    Ok(out)
}

/// Long enough, and not one of the simplest.
pub fn check(name: &str, password: &str) -> Result<()> {
    if password.chars().count() < SHORTEST {
        return Err(Error::Invalid("a password needs at least 12 characters"));
    }
    if password.len() > LONGEST {
        return Err(Error::Invalid("the password is too long"));
    }
    let lower = password.to_lowercase();
    let mut different: Vec<char> = lower.chars().collect();
    different.sort_unstable();
    different.dedup();
    let name = name.trim().to_lowercase();
    let rest = lower.replace(&name, "");
    let common = ["password", "passwort", "123456", "qwerty", "qwertz"];
    let rest = common.iter().fold(rest, |r, c| r.replace(c, ""));
    if different.len() < 5 || rest.chars().count() < 6 {
        return Err(Error::Invalid("this password is too easy to guess"));
    }
    Ok(())
}

impl Stored {
    pub fn new(password: &str) -> Result<Self> {
        let salt: [u8; 16] = random()?;
        let hash = hash(password, &salt, COST);
        Ok(Self {
            salt: salt.to_vec(),
            hash: hash
                .ok_or(Error::Invalid("the password cannot be stored"))?
                .to_vec(),
            memory: COST.0,
            passes: COST.1,
        })
    }

    /// Of no account. Checking it takes as long as checking a real one, so that the time does
    /// not tell which names there are.
    pub fn nobody() -> Self {
        Self {
            salt: vec![7; 16],
            hash: vec![0; 32],
            memory: COST.0,
            passes: COST.1,
        }
    }

    pub fn matches(&self, password: &str) -> bool {
        let shortened = password.len() <= LONGEST;
        let password = if shortened { password } else { "" };
        let hash = hash(password, &self.salt, (self.memory, self.passes));
        let same = hash.is_some_and(|h| bool::from(h.as_slice().ct_eq(&self.hash)));
        same && shortened
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2id_as_in_its_rfc() {
        // RFC 9106 has a vector with a secret and associated data, which are not used here.
        // This one is of the reference implementation (test.c, Argon2id, version 0x13).
        let params = Params::new(65536, 2, 1, Some(32)).unwrap();
        let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut out = [0; 32];
        argon
            .hash_password_into(b"password", b"somesalt", &mut out)
            .unwrap();
        let hex: String = out.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "09316115d5cf24ed5a15a31a3ba326e5cf32edc24702987c02b6566f61913cf7"
        );
        assert_eq!(hash("password", b"somesalt", (65536, 2)), Some(out));
    }

    #[test]
    fn only_the_right_password_fits() {
        let stored = Stored::new("a long pass phrase").unwrap();
        assert!(stored.matches("a long pass phrase"));
        for wrong in [
            "",
            "a long pass phras",
            "A long pass phrase",
            &"a".repeat(9999),
        ] {
            assert!(!stored.matches(wrong));
            assert!(!Stored::nobody().matches(wrong));
        }
        let again = Stored::new("a long pass phrase").unwrap();
        assert!(again.salt != stored.salt && again.hash != stored.hash);
        // A file that somebody changed cannot take all of the memory.
        let mut greedy = stored.clone();
        greedy.memory = u32::MAX;
        assert!(!greedy.matches("a long pass phrase"));
    }

    #[test]
    fn simple_passwords_are_refused() {
        for bad in [
            "",
            "short",
            "aaaaaaaaaaaaaaaa",
            "password1234",
            "radiology-radiology1",
            "ababababcdcdcd",
            &"long word ".repeat(40),
        ] {
            assert!(check("radiology", bad).is_err(), "{bad}");
        }
        assert!(check("radiology", "quiet river 42 stones").is_ok());
        assert!(check("", "übermäßig lang").is_ok());
    }
}
