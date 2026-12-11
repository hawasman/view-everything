//! Apps.

use rune::{Cx, El};
use ve_engine::ui::Page;

use super::PageDef;
use crate::state::State;
use crate::theme::Palette;

pub const PAGE: PageDef = PageDef {
    page: Page::Apps,
    title: "Apps",
    rail: None,
    group: Some("Performance"),
    has_query: false,
    shown: super::always,
    view,
};

fn view(_: &State, _: &mut Cx<State>, p: &Palette) -> El {
    super::placeholder(&PAGE, p)
}
