//! The Timeline dock (ADR-0015): the Moment on every page, the Span on Network (where it was
//! dragged), and Back to Live once either is set, which clears both. Each Module's lane
//! (Snapshots, Performance, Network) joins it with that Module's page.

use chrono::{Local, TimeZone};
use rune::{El, col, row, text};
use ve_engine::timeline::Moment;
use ve_engine::ui::{Command, Page};

use crate::commands;
use crate::pages;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{Kind, button};

/// How the dock names the Moment.
pub fn moment_label(moment: Moment, now: i64) -> String {
    match moment {
        Moment::Live => "Moment: Live".to_owned(),
        Moment::At(time) => match Local.timestamp_opt(time, 0).earliest() {
            Some(at) if (now - time).abs() < 24 * 3600 => format!("At {}", at.format("%H:%M:%S")),
            Some(at) => format!("At {}", at.format("%Y-%m-%d")),
            None => "At an unknown time".to_owned(),
        },
    }
}

pub fn view(s: &State, p: &Palette) -> El {
    let live = commands::is_live(s);
    let mut bar = row()
        .key("dock/row")
        .w_full()
        .h(theme::DOCK_H)
        .gap(theme::GAP)
        .center_y()
        .child(text("Timeline").font(theme::BODY_STRONG).color(p.text))
        .child(
            text(moment_label(s.moment, s.reading.now).as_str())
                .key("dock/moment")
                .font(theme::BODY)
                .color(if live { p.muted } else { p.text }),
        );
    // The Span is Network's: other pages ignore it, so the dock names it there only.
    if let Some(span) = s.span.filter(|_| s.page == Page::Network) {
        bar = bar.child(
            text(format!("Span: {}", pages::network::span_label(span.from, span.to, s.reading.now)).as_str())
                .key("dock/span")
                .font(theme::BODY)
                .color(p.text),
        );
    }
    bar = bar.child(rune::el().grow(1.0));
    if !live {
        bar = bar.child(button("dock/live", "Back to Live", Kind::Ghost, false, p, |s: &mut State, _| {
            let _ = commands::run(s, Command::Moment(Moment::Live));
        }));
    }
    let dock = col()
        .key("dock")
        .w_full()
        .px(theme::PAD)
        .fill(p.ground)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
        .child(bar);
    // The page's Module lane, under the dock's row while that page shows.
    match pages::def(s.page).lane {
        Some(lane) => dock.pb(theme::INNER).child(lane(s, p)),
        None => dock,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_and_a_day_old_moment_read_differently() {
        assert_eq!(moment_label(Moment::Live, 0), "Moment: Live");
        let now = 1_700_000_000;
        assert!(moment_label(Moment::At(now - 60), now).contains(':'));
        assert!(moment_label(Moment::At(now - 3 * 86_400), now).contains('-'));
    }
}
