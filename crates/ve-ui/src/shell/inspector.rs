//! The Inspector on the right (ADR-0015): what is selected anywhere, in one shape: kind, title,
//! facts. Esc clears it; leaving a page clears it.

use rune::{El, ScrollSpec, Tx, col, text};

use crate::pages;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, caption};

pub fn view(s: &State, p: &Palette) -> El {
    let panel = col()
        .key("inspector")
        .w(theme::INSPECTOR_W)
        .h_full()
        .padding(theme::PAD)
        .gap(theme::GAP)
        .fill(p.ground)
        .border_sides([0.0, 0.0, 0.0, 1.0], p.border)
        .child(text("Inspector").font(theme::SMALL).color(p.muted));
    let Some(sel) = &s.selection else {
        return panel.child(caption("Select an Entry, a Location or a Task to see it here.", p).wrap());
    };
    let title = if sel.name.is_empty() { sel.id.as_str() } else { sel.name.as_str() };
    let mut panel = panel
        .child(text(sel.kind).key("inspector/kind").font(theme::SMALL).color(p.muted))
        .child(text(title).key("inspector/title").font(theme::SECTION).color(p.text).wrap())
        .child(text(sel.id.as_str()).key("inspector/id").font(theme::SMALL).color(p.muted).wrap());
    // An Entry anywhere can be shown among its siblings in Browse (`crate::actions`).
    if sel.kind == "Entry" && !sel.id.is_empty() {
        let path = std::path::PathBuf::from(&sel.id);
        panel = panel.child(widgets::button(
            "inspector/show-in-browse",
            "Show in Browse",
            Kind::Secondary,
            s.engine.is_none(),
            p,
            move |s: &mut State, _: &mut Tx| crate::actions::show_in_browse(s, path.clone()),
        ));
    }
    // What the page that put it here knows of it, scrolling when it is long (a command line),
    // then what else the page draws of it.
    let def = pages::def(s.page);
    let more = def.inspector.and_then(|draw| draw(s, p));
    let facts = def.facts.map_or_else(Vec::new, |facts| facts(s));
    if facts.is_empty() && more.is_none() {
        return panel;
    }
    let mut list = col()
        .key("inspector/facts")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(theme::GAP)
        .scroll(ScrollSpec::default());
    for (i, (label, value)) in facts.into_iter().enumerate() {
        list = list.child(
            col()
                .key(format!("inspector/fact/{i}"))
                .w_full()
                .gap(theme::TIGHT)
                .child(caption(&label, p))
                .child(text(breakable(&value)).font(theme::BODY).color(p.text).wrap()),
        );
    }
    match more {
        Some(more) => panel.child(list.child(more)),
        None => panel.child(list),
    }
}

/// `value` with a line break allowed after each `/`, `=` and `,`: Rune's text wraps only where
/// the line-break rules allow and has no break-anywhere, so a path or a command line with no
/// space would run out of the Inspector.
fn breakable(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + value.len() / 8);
    for c in value.chars() {
        out.push(c);
        if matches!(c, '/' | '=' | ',') {
            out.push('\u{200B}');
        }
    }
    out
}
