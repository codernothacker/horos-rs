//! Steps for MPR and fusion. Data: `examples/make_test_data/mpr.rs`.

use super::Step;
use super::base::{Dock, ShowTab, TearOff};
use crate::feature::{Command, FeatureTab, Kind, Request};

pub fn steps() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(ShowTab::new("mpr", FeatureTab(Kind::Mpr, 1), |app| {
            let series = app.browser.preview().and_then(|p| p.first());
            let series = series.ok_or("no series")?.id;
            Ok(Request::To(Kind::Mpr, Command::OpenSeries(series)))
        })),
        Box::new(TearOff(1)),
        Box::new(Dock(1)),
    ]
}
