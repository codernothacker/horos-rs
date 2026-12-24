//! Steps for reports. Data: `examples/make_test_data/report.rs`.

use super::Step;
use super::base::{Dock, ShowTab, TearOff};
use crate::feature::{Command, FeatureTab, Kind, Request};

pub fn steps() -> Vec<Box<dyn Step>> {
    let show = ShowTab::new("report", FeatureTab(Kind::Report, 1), |app| {
        let study = app.browser.row(0).ok_or("no study")?.id;
        Ok(Request::To(Kind::Report, Command::Reports(study)))
    });
    vec![Box::new(show), Box::new(TearOff(1)), Box::new(Dock(1))]
}
