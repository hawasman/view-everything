//! Throwaway spike (#81): a Rune window showing live Index counts from the engine.
//!
//! `spike-rune` starts the engine in-process (Index kept in memory, never saved, so the user's
//! Index is untouched), Syncs the fixed, local Volumes, and shows the counts as the Sync runs.
//! `spike-rune --snap out.png --tree tree.json --scene syncing` renders the same view headless
//! from fixed counts, with no engine. Cutover (#105) deletes this crate.

use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use rune::tok::{self, radius, space, type_};
use rune::{AppSpec, Cx, El, Tx, Waker, col, el, row, text};
use ve_engine::format::count;
use ve_engine::{Config, Engine, Phase};

/// What the window shows: one reading of the engine.
#[derive(Clone, Debug, Default, PartialEq)]
struct Counts {
    phase: Stage,
    /// Live Entries in the Index.
    entries: u64,
    /// Entries read from the filesystem by the running Sync.
    read: u64,
    /// Volumes in the Index.
    volumes: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Loading,
    Syncing {
        volumes: usize,
        catching_up: bool,
    },
    Idle,
}

impl Stage {
    fn label(&self) -> String {
        match self {
            Stage::Loading => "Loading the Index".to_owned(),
            Stage::Syncing { volumes, catching_up } => {
                let what = if *catching_up { "Catch-up of" } else { "Syncing" };
                let noun = if *volumes == 1 { "Volume" } else { "Volumes" };
                format!("{what} {volumes} {noun}")
            }
            Stage::Idle => "Up to date".to_owned(),
        }
    }
}

impl From<&Phase> for Stage {
    fn from(phase: &Phase) -> Self {
        match phase {
            Phase::LoadingIndex => Stage::Loading,
            Phase::Syncing { volumes, catching_up, .. } => Stage::Syncing {
                volumes: volumes.len(),
                catching_up: *catching_up,
            },
            Phase::Idle => Stage::Idle,
        }
    }
}

#[derive(Default)]
struct State {
    counts: Counts,
}

/// The newest reading, written by the sampler thread and copied into `State` by `poll`.
static LATEST: OnceLock<Mutex<Counts>> = OnceLock::new();

fn read(engine: &Engine) -> Counts {
    let phase = Stage::from(&engine.shared.status.lock().phase);
    let read = engine.shared.progress.entries();
    // Taken off the UI thread: a Sync holds the Index's write lock while it applies a batch.
    let index = engine.shared.index.read();
    Counts {
        phase,
        entries: index.live_count() as u64,
        read,
        volumes: index.volumes().count() as u64,
    }
}

fn setup(_: &mut State, waker: Waker) {
    // A headless `--snap` shows its scene's fixed counts; it starts no engine.
    if rune::is_headless() {
        return;
    }
    let mounted = ve_scan::discover_volumes();
    let volumes = mounted.iter().filter(|v| !v.removable && !v.network).cloned().collect();
    let config = Config {
        index_path: None,
        mounted,
        volumes,
        remotes: Vec::new(),
        intervals: Default::default(),
        categories: ve_core::CategoryMap::builtin(),
        live_helper: false,
    };
    // The engine's repaint is not needed: the sampler reads it four times a second.
    let engine = Engine::start(config, Arc::new(|| {}));
    let latest = LATEST.get_or_init(Default::default);
    thread::Builder::new()
        .name("spike-sampler".into())
        .spawn(move || {
            loop {
                let counts = read(&engine);
                let changed = {
                    let mut held = latest.lock().unwrap();
                    let changed = *held != counts;
                    *held = counts;
                    changed
                };
                if changed {
                    waker();
                }
                thread::sleep(Duration::from_millis(250));
            }
        })
        .expect("spawn sampler thread");
}

fn poll(s: &mut State, _: f64, _: &mut Tx) -> bool {
    let Some(latest) = LATEST.get() else { return false };
    let counts = latest.lock().unwrap().clone();
    if counts == s.counts {
        return false;
    }
    s.counts = counts;
    true
}

fn stat(key: &str, label: &str, value: String, t: &tok::Theme) -> El {
    row()
        .key(key)
        .w_full()
        .justify_between()
        .child(text(label).font(type_::BODY).color(t.text_secondary))
        .child(text(value.as_str()).key(format!("{key}/value")).font(type_::TITLE).color(t.text))
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(cx.system_dark());
    let c = &s.counts;
    let card = col()
        .key("counts")
        .w_full()
        .gap(space::S3)
        .padding(space::S6)
        .radius(radius::LG)
        .fill(t.card)
        .border(1.0, t.card_border)
        .child(text("Index").key("title").font(type_::SECTION).color(t.text_secondary))
        .child(text(c.phase.label().as_str()).key("phase").font(type_::TITLE).color(t.text))
        .child(stat("entries", "Entries", count(c.entries), &t))
        .child(stat("read", "Read by this Sync", count(c.read), &t))
        .child(stat("volumes", "Volumes", count(c.volumes), &t));
    col()
        .w_full()
        .h_full()
        .padding(space::S6)
        .fill(t.bg)
        .child(el().w_full().child(card))
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[
            ("syncing", |s| {
                s.counts = Counts {
                    phase: Stage::Syncing {
                        volumes: 2,
                        catching_up: false,
                    },
                    entries: 1_234_567,
                    read: 1_300_000,
                    volumes: 2,
                }
            }),
            ("idle", |s| {
                s.counts = Counts {
                    phase: Stage::Idle,
                    entries: 2_468_013,
                    read: 0,
                    volumes: 2,
                }
            }),
        ],
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("View Everything (Rune spike)", (420.0, 260.0), State::default, view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn the_view_shows_the_counts_it_was_given() {
        let state = State {
            counts: Counts {
                phase: Stage::Syncing {
                    volumes: 1,
                    catching_up: true,
                },
                entries: 1_234_567,
                read: 42,
                volumes: 1,
            },
        };
        let mut rt = Runtime::new(
            state,
            view,
            (420.0, 260.0),
            Env {
                system_dark: false,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        let a11y = rt.a11y_json();
        for shown in ["Catch-up of 1 Volume", "1,234,567", "42"] {
            assert!(a11y.contains(shown), "{shown} missing from {a11y}");
        }
    }

    #[test]
    fn a_sync_phase_names_its_volumes() {
        assert_eq!(
            Stage::Syncing {
                volumes: 2,
                catching_up: false
            }
            .label(),
            "Syncing 2 Volumes"
        );
        assert_eq!(Stage::Idle.label(), "Up to date");
    }
}
