//! Steps for film layout and printing. Data: `examples/make_test_data/print.rs`.

use super::Step;
use super::base::{Dock, ShowTab, TearOff};
use crate::feature::{Command, FeatureTab, Kind, Request};

pub fn steps() -> Vec<Box<dyn Step>> {
    let show = ShowTab::new("print", FeatureTab(Kind::Print, 1), |app| {
        let study = app.browser.row(0).ok_or("no study")?.id;
        let command = Command::Print { study, shown: None };
        Ok(Request::To(Kind::Print, command))
    });
    vec![Box::new(show), Box::new(TearOff(1)), Box::new(Dock(1))]
}
