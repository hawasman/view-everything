//! Network.

use rune::{Cx, El};
use ve_engine::ui::Page;

use super::{PageDef, RailGroup};
use crate::state::State;
use crate::theme::Palette;

pub const PAGE: PageDef = PageDef {
    page: Page::Network,
    title: "Network",
    rail: None,
    group: Some(RailGroup::Performance),
    has_query: false,
    foot: false,
    shown: |s| s.reading.has_network,
    view,
    lane: None,
    facts: None,
    inspector_body: None,
};

fn view(_: &State, _: &mut Cx<State>, p: &Palette) -> El {
    super::placeholder(&PAGE, p)
}
