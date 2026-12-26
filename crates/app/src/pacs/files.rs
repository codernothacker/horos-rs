//! Dialogs of the system for files and folders.

use super::Answer;
use crate::tasks::{Post, Tasks};
use std::pin::Pin;

/// What a file or folder is chosen for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    NodeRoots,
    NodeCertificate,
    NodeKey,
    ListenerCertificate,
    ListenerKey,
    ListenerRoots,
    ExportFolder,
    Mapping,
    /// Where the list of nodes is written.
    NodeList,
    /// Where one is read.
    NewNodes,
}

type Answering = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>;

pub type Dialog = fn(&Tasks, Purpose, Post<Answer>) -> Result<(), String>;

/// The answer comes as [`Answer::Picked`].
pub fn dialog(tasks: &Tasks, purpose: Purpose, post: Post<Answer>) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let dialog = rfd::AsyncFileDialog::new();
    let title = match purpose {
        Purpose::NodeRoots | Purpose::ListenerRoots => "Trusted certificates (PEM)",
        Purpose::NodeCertificate | Purpose::ListenerCertificate => "Certificate (PEM)",
        Purpose::NodeKey | Purpose::ListenerKey => "Key of the certificate (PEM)",
        Purpose::ExportFolder => "Folder for the de-identified copies",
        Purpose::NodeList => "File for the list of nodes",
        Purpose::NewNodes => "File with a list of nodes",
        Purpose::Mapping => "File that links the copies to the patients",
    };
    let dialog = dialog.set_title(title);
    let answer: Answering = match purpose {
        Purpose::ExportFolder => Box::pin(dialog.pick_folder()),
        Purpose::Mapping => {
            let dialog = dialog.set_file_name("patients-of-the-copies.txt");
            Box::pin(dialog.save_file())
        }
        Purpose::NodeList => {
            let dialog = dialog.set_file_name("nodes.json");
            Box::pin(dialog.save_file())
        }
        Purpose::NewNodes => {
            let dialog = dialog.add_filter("List of nodes", &["json"]);
            Box::pin(dialog.pick_file())
        }
        _ => Box::pin(dialog.pick_file()),
    };
    tasks.detached("pacs-dialog", move |_| {
        let picked = pollster::block_on(answer);
        let picked = picked.map(|f| f.path().to_owned());
        post.send(Answer::Picked(purpose, picked));
    })
}
