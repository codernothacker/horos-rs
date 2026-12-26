//! The list of nodes as a file, to set up another computer.
//!
//! Passwords are not in it, nor are the places of certificates and keys, which mean nothing on
//! another computer. That a certificate was compared, or a connection without protection was
//! allowed, is for the user there to decide again.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{NodeConfig, NodeOptions, NodeTls, NodeWeb, RetrieveMethod};

const FORMAT: &str = "dicom-nodes";
const VERSION: u32 = 1;
/// Of a file. More than any list has.
pub const MOST_BYTES: usize = 4 << 20;
const MOST_NODES: usize = 10_000;
const LONGEST: usize = 512;

#[derive(Serialize, Deserialize)]
struct File {
    format: String,
    version: u32,
    nodes: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    name: String,
    host: String,
    port: u16,
    ae_title: String,
    encrypted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    certificate_name: Option<String>,
    retrieve: RetrieveMethod,
    query: bool,
    send: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    web: Option<Web>,
    options: NodeOptions,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            name: String::new(),
            host: String::new(),
            port: 104,
            ae_title: String::new(),
            encrypted: false,
            certificate_name: None,
            retrieve: RetrieveMethod::default(),
            query: true,
            send: true,
            web: None,
            options: NodeOptions::default(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Web {
    address: String,
    user: String,
    query: bool,
}

/// What a file says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeList {
    pub nodes: Vec<NodeConfig>,
    /// Entries that are no node.
    pub unusable: u32,
}

/// The text of the file.
pub fn write_nodes<'a>(nodes: impl IntoIterator<Item = &'a NodeConfig>) -> String {
    let entry = |n: &NodeConfig| Entry {
        name: n.name.clone(),
        host: n.host.clone(),
        port: n.port,
        ae_title: n.ae_title.clone(),
        encrypted: n.tls.is_some(),
        certificate_name: n.tls.as_ref().and_then(|t| t.server_name.clone()),
        retrieve: n.retrieve,
        query: n.for_query,
        send: n.for_send,
        web: n.web.as_ref().map(|w| Web {
            address: w.address.clone(),
            user: w.user.clone(),
            query: w.query,
        }),
        options: n.options.clone(),
    };
    let file = File {
        format: FORMAT.into(),
        version: VERSION,
        nodes: nodes.into_iter().map(entry).collect(),
    };
    // Texts and numbers always have a form in JSON.
    serde_json::to_string_pretty(&file).unwrap_or_default() + "\n"
}

/// Read a file that [`write_nodes`] or somebody by hand has written.
pub fn read_nodes(bytes: &[u8]) -> Result<NodeList> {
    if bytes.len() > MOST_BYTES {
        return Err(Error::Invalid("the file is too large for a list of nodes"));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let file: File =
        serde_json::from_slice(bytes).map_err(|_| Error::Invalid("this is not a list of nodes"))?;
    if file.format != FORMAT {
        return Err(Error::Invalid("this is not a list of nodes"));
    }
    if file.version > VERSION {
        return Err(Error::Invalid(
            "a newer version of this program has written the list",
        ));
    }
    if file.nodes.len() > MOST_NODES {
        return Err(Error::Invalid("there are too many nodes in the list"));
    }
    let mut out = NodeList::default();
    for entry in file.nodes {
        match config(entry) {
            Some(node) => out.nodes.push(node),
            None => out.unusable += 1,
        }
    }
    Ok(out)
}

fn config(e: Entry) -> Option<NodeConfig> {
    let web = e.web.map(|w| {
        let mut web = NodeWeb::new(w.address.trim());
        web.user = w.user;
        web.query = w.query;
        let address: Option<viewer_fetch::Address> = web.address.parse().ok();
        // Asked when the list is added, see `NodeList`.
        web.plain = address.is_some_and(|a| !a.is_secure());
        web
    });
    let node = NodeConfig {
        name: e.name.trim().into(),
        host: e.host.trim().into(),
        port: e.port,
        ae_title: e.ae_title.trim().into(),
        tls: e.encrypted.then(|| NodeTls {
            server_name: e.certificate_name.clone(),
            ..NodeTls::default()
        }),
        retrieve: e.retrieve,
        for_query: e.query,
        for_send: e.send,
        web,
        options: e.options,
    };
    let sound = |t: &String| t.len() <= LONGEST && !t.contains(char::is_control);
    let usable = [&node.name, &node.host].into_iter().all(sound)
        && e.certificate_name.iter().all(sound)
        && node.web.iter().all(|w| sound(&w.address) && sound(&w.user))
        && node.check().is_ok();
    usable.then_some(node)
}
