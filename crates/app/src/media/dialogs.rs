//! Dialogs of the system for folders and files.

use super::Answer;
use crate::tasks::{Post, Tasks};
use std::pin::Pin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Where the export goes.
    Folder,
    /// What links de-identified copies to the patients.
    Mapping,
}

type Answering = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>;

/// The answer comes as [`Answer::Picked`] for the tab with this number.
pub type Dialog = fn(&Tasks, Purpose, u32, Post<Answer>) -> Result<(), String>;

pub fn dialog(tasks: &Tasks, purpose: Purpose, tab: u32, post: Post<Answer>) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let dialog = rfd::AsyncFileDialog::new();
    let answer: Answering = match purpose {
        Purpose::Folder => Box::pin(dialog.set_title("Folder for the export").pick_folder()),
        Purpose::Mapping => Box::pin(
            dialog
                .set_title("File that links the copies to the patients")
                .set_file_name("patients-of-the-copies.txt")
                .save_file(),
        ),
    };
    tasks.detached("media-dialog", move |_| {
        let picked = pollster::block_on(answer);
        let picked = picked.map(|f| f.path().to_owned());
        post.send(Answer::Picked(tab, purpose, picked));
    })
}
