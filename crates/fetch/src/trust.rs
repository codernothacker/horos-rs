//! Servers that are known by their certificate alone, because a person has compared it.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme,
};
use sha2::Digest;

use crate::address::Address;
use crate::client::{connect, resolve};
use crate::line::{Line, Patience};
use crate::{Error, Result};

/// Of a whole certificate, as browsers show it.
pub type Sha256 = [u8; 32];

#[derive(Clone, Debug)]
pub(crate) enum Pin {
    /// Only this certificate.
    Is(Sha256),
    /// Keeps the one that is shown, and refuses it: nothing is said to the server.
    Look(Arc<Mutex<Option<Sha256>>>),
}

#[derive(Debug)]
struct Known {
    pin: Pin,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Known {
    fn verify_server_cert(
        &self,
        shown: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let shown: Sha256 = sha2::Sha256::digest(shown).into();
        match &self.pin {
            // The name and the dates say nothing that the person has not confirmed.
            Pin::Is(known) if *known == shown => return Ok(ServerCertVerified::assertion()),
            Pin::Is(_) => {}
            Pin::Look(seen) => {
                *seen.lock().unwrap_or_else(PoisonError::into_inner) = Some(shown);
            }
        }
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    // That the server has the key of the certificate is checked as always.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, signed, known)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, signed, known)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let known = &self.provider.signature_verification_algorithms;
        known.supported_schemes()
    }
}

pub(crate) fn pinned(provider: Arc<CryptoProvider>, pin: Pin) -> Result<ClientConfig> {
    let known = Known {
        pin,
        provider: Arc::clone(&provider),
    };
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| Error::Tls)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(known))
        .with_no_client_auth();
    Ok(config)
}

/// The certificate that the server shows, for a person to compare. Nothing else is asked, and
/// nothing is trusted yet.
pub fn certificate_of(address: &Address, time: Duration, cancel: &AtomicBool) -> Result<Sha256> {
    if !address.secure {
        return Err(Error::NotProtected);
    }
    let patience = Patience {
        cancel,
        until: Instant::now() + time,
        idle: time,
        slow: (time, 0),
    };
    let seen = Arc::new(Mutex::new(None));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = pinned(provider, Pin::Look(Arc::clone(&seen)))?;
    let name = ServerName::try_from(address.host.clone()).map_err(|_| Error::Address)?;
    let (tcp, _) = connect(address, false, resolve, time, &patience)?;
    let mut line = Line::new(tcp, patience).map_err(|_| Error::NotReached)?;
    let mut session = ClientConnection::new(Arc::new(config), name).map_err(|_| Error::Tls)?;
    // Ends with the refusal of the certificate.
    let end = session.complete_io(&mut line);
    let seen = seen.lock().unwrap_or_else(PoisonError::into_inner).take();
    match (seen, end) {
        (Some(seen), _) => Ok(seen),
        (None, Err(e)) => Err(match crate::line::why(e) {
            Error::CutOff => Error::Tls,
            e => e,
        }),
        (None, Ok(_)) => Err(Error::Tls),
    }
}
