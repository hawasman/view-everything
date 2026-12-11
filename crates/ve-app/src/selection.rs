//! How a selected row is drawn, and the click modifiers the selection model reads.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// The highlight of a selected row. It is a child of the row, so the Table's own faint
/// selected-row background (it paints the last plainly clicked row, whether or not that row is
/// still in the selection) never hides it; the last-clicked row also gets a ring.
pub fn highlight(last: bool, cx: &App) -> Div {
    let p = crate::theme::palette(cx);
    div()
        .absolute()
        .inset_0()
        .rounded(px(8.))
        .bg(p.active)
        .when(last, |d| d.border_1().border_color(p.control))
}

/// The modifiers of a click, for [`ve_ui_model::selection::Selection::click`].
pub fn modifiers(m: &Modifiers) -> ve_ui_model::selection::Modifiers {
    ve_ui_model::selection::Modifiers {
        control: m.control,
        platform: m.platform,
        shift: m.shift,
    }
}
