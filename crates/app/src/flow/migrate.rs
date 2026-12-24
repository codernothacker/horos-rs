//! Steps for taking over the database of Horos. Data: `examples/make_test_data/migrate.rs`.

use super::Step;
use super::base::{Dock, ShowTab, TearOff};
use crate::feature::{Command, FeatureTab, Kind, Request};

pub fn steps() -> Vec<Box<dyn Step>> {
    let show = ShowTab::new("migrate", FeatureTab(Kind::Migrate, 1), |_| {
        Ok(Request::To(Kind::Migrate, Command::Open))
    });
    vec![Box::new(show), Box::new(TearOff(1)), Box::new(Dock(1))]
}
