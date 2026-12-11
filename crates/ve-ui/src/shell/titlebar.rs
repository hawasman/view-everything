//! The window's one title bar, drawn by the app in place of the system's: the Query box in a
//! band that moves the window (double press maximises), with the window's own controls at its
//! ends (macOS traffic lights; caption buttons Rune draws on Windows and Linux, `own_frame`).

use rune::{Cx, El, Tx, el, row, text, text_input};
use ve_engine::ui::Command;

use crate::commands;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::tag;

/// The title bar the window opens with (`App::titlebar`).
pub fn spec() -> rune::Titlebar {
    rune::Titlebar::new(theme::TITLEBAR_H).own_frame(true)
}

pub fn view(s: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    let insets = cx.chrome_insets();
    row()
        .key("titlebar")
        .w_full()
        .h(theme::TITLEBAR_H)
        .px(theme::PAD)
        .center_y()
        .fill(p.ground)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
        .window_drag()
        .child(el().w(insets.leading))
        .child(query_box(s, p))
        .child(el().grow(1.0))
        .child(el().w(insets.trailing))
}

/// The Query: `/` focuses it from any page; Esc drops its terms, then its scope.
fn query_box(s: &State, p: &Palette) -> El {
    let field = text_input(&s.query, theme::BODY)
        .key("query")
        .label("Query")
        .single_line()
        .grow(1.0)
        .color(p.text)
        .placeholder("Find Entries: a name, ext:pdf, size:>1mb", p.muted)
        .on_edit(|s: &mut State| &mut s.query)
        .on_input_change(|s: &mut State, _: &mut Tx| commands::query_changed(s));
    let mut b = row()
        .key("query-box")
        .grow(1.0)
        .max_w(theme::QUERY_MAX_W)
        .h(theme::CONTROL_H)
        .pl(theme::INNER)
        .pr(theme::GAP)
        .gap(theme::INNER)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(tag("query/scope", "Files · Index", p))
        .child(field);
    if !s.query.text.is_empty() {
        b = b.child(
            row()
                .key("query/clear")
                .role("button")
                .label("Clear the Query")
                .size(theme::CHIP_H, theme::CHIP_H)
                .center()
                .radius(theme::RADIUS_CHIP)
                .hover(p.active)
                .on_press(|s: &mut State| {
                    let _ = commands::run(s, Command::Query(String::new()));
                })
                .child(text("×").font(theme::BODY).color(p.muted)),
        );
    }
    b.child(text("/").key("query/hint").font(theme::SMALL).color(p.muted))
}
