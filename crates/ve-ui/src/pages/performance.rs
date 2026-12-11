//! Performance.

use rune::{Cx, El};
use ve_engine::ui::Page;

use super::{PageDef, RailGroup};
use crate::state::State;
use crate::theme::Palette;

pub const PAGE: PageDef = PageDef {
    page: Page::Performance,
    title: "Performance",
    rail: Some("System"),
    group: Some(RailGroup::Performance),
    has_query: false,
    foot: false,
    shown: |s| s.reading.has_performance,
    view,
    facts: None,
    lane: None,
};

fn view(_: &State, _: &mut Cx<State>, p: &Palette) -> El {
    super::placeholder(&PAGE, p)
}
