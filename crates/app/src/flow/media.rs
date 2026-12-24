//! Steps for folders and discs with a DICOMDIR, read and written. Data: `examples/make_test_data/media.rs`.

use super::Step;
use super::base::{Dock, ShowTab, TearOff};
use crate::feature::{Command, FeatureTab, Kind, Request};

pub fn steps() -> Vec<Box<dyn Step>> {
    let show = ShowTab::new("media", FeatureTab(Kind::Media, 1), |app| {
        let study = app.browser.row(0).ok_or("no study")?.id;
        Ok(Request::To(Kind::Media, Command::Export(vec![study])))
    });
    vec![Box::new(show), Box::new(TearOff(1)), Box::new(Dock(1))]
}
