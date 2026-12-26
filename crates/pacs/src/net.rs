//! Clients for nodes, from the stored settings.

use std::fs;
use std::path::Path;
use std::time::Duration;

use viewer_net::{
    ClientAuth, ClientConfig, DicomClient, RemoteNode, SendAs, TlsClient, TlsServer, uid,
};

use crate::compress::JPEG_2000;
use crate::error::Reason;
use crate::model::{ListenerTls, NodeConfig, NodeTls, SendFormat};

fn read(path: &Path) -> Result<Vec<u8>, Reason> {
    fs::read(path).map_err(|_| Reason::TlsFiles)
}

fn unusable(_: viewer_net::Error) -> Reason {
    Reason::TlsFiles
}

fn client_tls(tls: &NodeTls) -> Result<TlsClient, Reason> {
    let mut client = match &tls.roots {
        Some(path) => TlsClient::from_pem_roots(&read(path)?),
        None => TlsClient::from_system_roots(),
    }
    .map_err(unusable)?;
    if let Some(identity) = &tls.identity {
        client = client
            .with_identity(&read(&identity.certificate)?, &read(&identity.key)?)
            .map_err(unusable)?;
    }
    Ok(match &tls.server_name {
        Some(name) => client.with_server_name(name),
        None => client,
    })
}

pub(crate) fn server_tls(tls: &ListenerTls) -> Result<TlsServer, Reason> {
    let roots = tls.client_roots.as_deref().map(read).transpose()?;
    let auth = match &roots {
        Some(roots_pem) => ClientAuth::Required { roots_pem },
        None => ClientAuth::NotRequired,
    };
    let (certificate, key) = (read(&tls.identity.certificate)?, read(&tls.identity.key)?);
    TlsServer::from_pem(&certificate, &key, auth).map_err(unusable)
}

/// Reads the certificate files, so call it where blocking is allowed.
pub(crate) fn client(our_ae: &str, node: &NodeConfig) -> Result<DicomClient, Reason> {
    let mut remote = RemoteNode::new(&node.host, node.port, &node.ae_title);
    if let Some(tls) = &node.tls {
        remote = remote.with_tls(client_tls(tls)?);
    }
    let (mut config, options) = (ClientConfig::new(our_ae), &node.options);
    config.timeouts.connect = Duration::from_secs(options.connect_limit.into());
    config.timeouts.response = Duration::from_secs(options.answer_limit.into());
    let association = options.answer_limit.min(30).max(options.connect_limit);
    config.timeouts.association = Duration::from_secs(association.into());
    config.character_set = options.character_set.clone();
    config.send_as = match options.send_as {
        SendFormat::Stored => SendAs::Stored,
        SendFormat::ExplicitVr => SendAs::Uncompressed(uid::EXPLICIT_VR_LE.into()),
        SendFormat::ImplicitVr => SendAs::Uncompressed(uid::IMPLICIT_VR_LE.into()),
        SendFormat::Jpeg2000 => SendAs::Compressed(JPEG_2000.into()),
    };
    Ok(DicomClient::new(config, remote))
}
