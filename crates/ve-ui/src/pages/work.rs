//! Work.

use rune::{Cx, El};
use ve_engine::ui::Page;

use super::PageDef;
use crate::state::State;
use crate::theme::Palette;

pub const PAGE: PageDef = PageDef {
    page: Page::Work,
    title: "Work",
    rail: None,
    group: None,
    has_query: false,
    foot: true,
    shown: super::always,
    view,
    facts: None,
    lane: None,
};

fn view(_: &State, _: &mut Cx<State>, p: &Palette) -> El {
    super::placeholder(&PAGE, p)
}
