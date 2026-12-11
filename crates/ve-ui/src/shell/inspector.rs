//! The Inspector on the right (ADR-0015): what is selected anywhere, in one shape: kind, title,
//! facts. Esc clears it; leaving a page clears it.

use rune::{El, col, text};

use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::caption;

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
    panel
        .child(text(sel.kind).key("inspector/kind").font(theme::SMALL).color(p.muted))
        .child(text(title).key("inspector/title").font(theme::SECTION).color(p.text).wrap())
        .child(text(sel.id.as_str()).key("inspector/id").font(theme::SMALL).color(p.muted).wrap())
}
