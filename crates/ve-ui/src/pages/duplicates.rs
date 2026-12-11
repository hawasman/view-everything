//! Duplicates.

use rune::{Cx, El};
use ve_engine::ui::Page;

use super::{PageDef, RailGroup};
use crate::state::State;
use crate::theme::Palette;

pub const PAGE: PageDef = PageDef {
    page: Page::Duplicates,
    title: "Duplicates",
    rail: None,
    group: Some(RailGroup::Files),
    has_query: false,
    foot: false,
    shown: super::always,
    view,
    facts: None,
    lane: None,
};

fn view(_: &State, _: &mut Cx<State>, p: &Palette) -> El {
    super::placeholder(&PAGE, p)
}
