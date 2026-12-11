//! The Inspector on the right (ADR-0015): what is selected anywhere, in one shape: kind, title,
//! facts. Esc clears it; leaving a page clears it.

use rune::{El, Tx, col, row, text};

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
    let facts = crate::pages::def(s.page).facts.map(|f| f(s)).unwrap_or_default();
    for (i, (label, value)) in facts.iter().enumerate() {
        panel = panel.child(
            row()
                .key(format!("inspector/fact/{i}"))
                .w_full()
                .gap(theme::GAP)
                .child(text(label.as_str()).font(theme::SMALL).color(p.muted).grow(1.0))
                .child(text(value.as_str()).font(theme::SMALL).color(p.text)),
        );
    }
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
    panel
}
