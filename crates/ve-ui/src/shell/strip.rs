//! The status strip at the window's foot, on every page: the running Sync, Last Synced,
//! Offline Volumes, unreadable folders, problems; then the Entries count at the right.

use rune::{El, row, text};
use ve_engine::format::count;

use crate::state::{Stage, State};
use crate::theme::{self, Palette};
use crate::widgets::{divider, dot};

/// How an item looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    /// A dot in the data hue before it: something runs.
    Running,
    /// Warning colour: something needs a look.
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub text: String,
    pub tone: Tone,
}

fn item(text: impl Into<String>, tone: Tone) -> Item {
    Item { text: text.into(), tone }
}

/// The strip's left-hand items, in order. Dividers go only between items, so with no Task
/// running the strip starts with Last Synced (#107).
pub fn items(s: &State) -> Vec<Item> {
    let snap = &s.snapshot;
    let mut items = Vec::new();
    match &snap.stage {
        Stage::Loading => items.push(item("Loading the saved Index…", Tone::Running)),
        Stage::Syncing {
            names,
            catching_up,
            paused,
            read,
            seconds,
        } => {
            let what = if *catching_up { "Catching up" } else { "Syncing" };
            if *paused {
                items.push(item(format!("{what} {} — Paused", names.join(", ")), Tone::Warning));
            } else {
                let line = format!("{what} {} — {} Entries read, {seconds}s", names.join(", "), count(*read));
                items.push(item(line, Tone::Running));
            }
        }
        Stage::Idle => {}
    }
    if !matches!(snap.stage, Stage::Loading)
        && let Some(label) = ve_engine::last_synced_label(snap.oldest_synced, snap.now)
    {
        items.push(item(label, Tone::Plain));
    }
    if snap.offline > 0 {
        items.push(item(format!("{} Offline", snap.offline), Tone::Warning));
    }
    if snap.unreadable > 0 {
        items.push(item(format!("{} folders unreadable", count(snap.unreadable)), Tone::Plain));
    }
    for problem in s.problems() {
        items.push(item(problem.clone(), Tone::Warning));
    }
    items
}

pub fn view(s: &State, p: &Palette) -> El {
    let mut strip = row()
        .key("strip")
        .w_full()
        .h(theme::STRIP_H)
        .px(theme::PAD)
        .gap(theme::GAP)
        .center_y()
        .fill(p.ground)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
        .clip_x();
    for (i, it) in items(s).into_iter().enumerate() {
        if i > 0 {
            strip = strip.child(divider(format!("strip/divider/{i}"), p));
        }
        let ink = if it.tone == Tone::Warning { p.warning } else { p.muted };
        let mut line = row().key(format!("strip/item/{i}")).gap(theme::INNER).center_y().shrink();
        if it.tone == Tone::Running {
            line = line.child(dot(p.accent));
        }
        strip = strip.child(line.child(text(it.text.as_str()).font(theme::SMALL).color(ink).truncate()));
    }
    strip.child(rune::el().grow(1.0)).child(
        row()
            .key("strip/entries")
            .gap(theme::TIGHT)
            .child(text(count(s.snapshot.entries).as_str()).font(theme::SMALL).color(p.text))
            .child(text("Entries").font(theme::SMALL).color(p.muted)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Snapshot;

    fn idle() -> Snapshot {
        Snapshot {
            stage: Stage::Idle,
            oldest_synced: Some(Some(1_000)),
            now: 1_030,
            entries: 12,
            ..Snapshot::default()
        }
    }

    #[test]
    fn with_no_task_running_the_strip_starts_with_last_synced() {
        let items = items(&State {
            snapshot: idle(),
            ..State::default()
        });
        assert!(items[0].text.starts_with("Last synced"), "{items:?}");
    }

    #[test]
    fn a_running_sync_comes_first_then_last_synced() {
        let snap = Snapshot {
            stage: Stage::Syncing {
                names: vec!["Data".into()],
                catching_up: false,
                paused: false,
                read: 1_500,
                seconds: 3,
            },
            ..idle()
        };
        let items = items(&State {
            snapshot: snap,
            startup_problems: vec!["Settings ignored: bad".into()],
            ..State::default()
        });
        let texts: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(texts[0], "Syncing Data — 1,500 Entries read, 3s");
        assert!(texts[1].starts_with("Last synced"));
        assert_eq!(items.last().unwrap().tone, Tone::Warning);
    }

    #[test]
    fn loading_shows_no_last_synced() {
        let snap = Snapshot {
            stage: Stage::Loading,
            ..idle()
        };
        let s = State {
            snapshot: snap,
            ..State::default()
        };
        assert_eq!(items(&s).len(), 1);
    }
}
