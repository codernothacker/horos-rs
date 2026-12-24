//! Steps for PACS. Data: `examples/make_test_data/pacs.rs`.

use super::Step;
use super::base::ShowTab;
use crate::feature::{FeatureTab, Kind, Request};

pub fn steps() -> Vec<Box<dyn Step>> {
    let tab = FeatureTab(Kind::Pacs, 1);
    vec![Box::new(ShowTab::new("pacs", tab, |_| {
        Ok(Request::Show(FeatureTab(Kind::Pacs, 1)))
    }))]
}
