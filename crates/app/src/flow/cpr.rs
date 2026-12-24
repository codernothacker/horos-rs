//! Steps for curved reformation. Data: `examples/make_test_data/cpr.rs`.

use super::Step;
use super::base::{Dock, ShowTab, TearOff};
use crate::feature::{Command, FeatureTab, Kind, Request};

pub fn steps() -> Vec<Box<dyn Step>> {
    let show = ShowTab::new("cpr", FeatureTab(Kind::Cpr, 1), |app| {
        let series = app.browser.preview().and_then(|p| p.first());
        let series = series.ok_or("no series")?.id;
        Ok(Request::To(Kind::Cpr, Command::OpenSeries(series)))
    });
    vec![Box::new(show), Box::new(TearOff(1)), Box::new(Dock(1))]
}
