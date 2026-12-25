//! A certificate that this computer signs itself, and fingerprints.

use std::fs;
use std::io::Write;
use std::net::{IpAddr, UdpSocket};
use std::path::Path;

use rcgen::{
    CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose, SanType,
};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::model::WebTls;
use crate::store::now;

const DAYS: i64 = 397;

/// In pairs of digits, as browsers show it.
pub fn fingerprint(certificate: &Path) -> Result<String> {
    let first = CertificateDer::from_pem_file(certificate).map_err(|_| Error::Certificate)?;
    let hash = Sha256::digest(&first);
    let pairs: Vec<String> = hash.iter().map(|b| format!("{b:02X}")).collect();
    Ok(pairs.join(":"))
}

/// The address that other computers of the network see. Nothing is sent to find it out.
pub fn own_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // An address for documentation. For UDP this only chooses the way out.
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_unspecified() && !address.is_loopback()).then_some(address)
}

/// A name of a computer, or an address.
pub(crate) fn is_name(name: &str) -> bool {
    name.parse::<IpAddr>().is_ok()
        || ((1..=253).contains(&name.len())
            && name.split('.').all(|part| {
                let good = |c: char| c.is_ascii_alphanumeric() || c == '-';
                (1..=63).contains(&part.len())
                    && part.chars().all(good)
                    && !part.starts_with('-')
                    && !part.ends_with('-')
            }))
}

/// Writes `web-certificate.pem` and `web-key.pem` into `folder`, for this computer and the
/// given names and addresses. It is valid for about a year. Files that are there are replaced.
/// The folder is closed to other users of the computer.
pub fn create_certificate(folder: &Path, names: &[String]) -> Result<WebTls> {
    let failed = |_: rcgen::Error| Error::Certificate;
    let mut all = vec!["localhost".to_owned(), "127.0.0.1".into()];
    all.extend(names.iter().map(|n| n.trim().to_owned()));
    all.dedup();
    if all.iter().any(|n| !is_name(n)) {
        return Err(Error::Invalid("this is not the name of a computer"));
    }
    let mut params = CertificateParams::new(Vec::new()).map_err(failed)?;
    params.subject_alt_names = all
        .iter()
        .map(|name| match name.parse::<IpAddr>() {
            Ok(address) => Ok(SanType::IpAddress(address)),
            Err(_) => Ok(SanType::DnsName(name.as_str().try_into().map_err(failed)?)),
        })
        .collect::<Result<_>>()?;
    params
        .distinguished_name
        .push(DnType::CommonName, "DICOM viewer on this computer");
    let day = |days: i64| {
        let (year, month, day) = date(now().div_euclid(86_400) + days);
        rcgen::date_time_ymd(year, month, day)
    };
    (params.not_before, params.not_after) = (day(-1), day(DAYS));
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let key = KeyPair::generate().map_err(failed)?;
    let certificate = params.self_signed(&key).map_err(failed)?;

    crate::rights::close(folder)?;
    let out = WebTls {
        certificate: folder.join("web-certificate.pem"),
        key: folder.join("web-key.pem"),
    };
    write(&out.key, &key.serialize_pem())?;
    write(&out.certificate, &certificate.pem())?;
    Ok(out)
}

/// Whole or not at all, and for the user alone. On Windows a file gets the rights of its folder.
fn write(path: &Path, text: &str) -> Result<()> {
    let beside = path.with_extension("new");
    let _ = fs::remove_file(&beside);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&beside)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&beside, path)?;
    Ok(())
}

/// Of days since 1970, by the method of Howard Hinnant.
fn date(days: i64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year as i32,
        month as u8,
        (doy - (153 * mp + 2) / 5 + 1) as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        // By `date -u -r`.
        for (days, wanted) in [
            (0, (1970, 1, 1)),
            (11_016, (2000, 2, 29)),
            (20_819, (2027, 1, 1)),
            (20_818, (2026, 12, 31)),
        ] {
            assert_eq!(date(days), wanted);
        }
    }

    #[test]
    fn a_certificate_of_our_own() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["viewer-3.example".to_owned(), "192.0.2.5".into()];
        let tls = create_certificate(dir.path(), &names).unwrap();
        let first = fingerprint(&tls.certificate).unwrap();
        assert_eq!((first.len(), first.matches(':').count()), (95, 31));
        // Another key each time.
        create_certificate(dir.path(), &names).unwrap();
        assert_ne!(fingerprint(&tls.certificate).unwrap(), first);
        for bad in ["a b", "", "x/../y", "-a", "a..b", "http://a"] {
            assert!(create_certificate(dir.path(), &[bad.to_owned()]).is_err());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&tls.key).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0);
        }
        assert!(fingerprint(&tls.key).is_err());
    }
}
