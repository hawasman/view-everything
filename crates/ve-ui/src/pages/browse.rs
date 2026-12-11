//! Browse.

use rune::{Cx, El};
use ve_engine::ui::Page;

use super::{PageDef, RailGroup};
use crate::state::State;
use crate::theme::Palette;

pub const PAGE: PageDef = PageDef {
    page: Page::Browse,
    title: "Browse",
    rail: None,
    group: Some(RailGroup::Files),
    has_query: true,
    foot: false,
    shown: super::always,
    view,
    lane: None,
    facts: None,
};

fn view(s: &State, _: &mut Cx<State>, p: &Palette) -> El {
    crate::table::demo::page(super::placeholder(&PAGE, p), s, p)
}
