//! What the window holds: the page, the Query, what the Inspector shows, the Moment, and the
//! latest reading of the Engine ([`Reading`]) that the shell's status strip, rail and pages draw.

use std::sync::Arc;

use rune::TextEdit;
use ve_engine::timeline::Moment;
use ve_engine::ui::{Page, Selection, Span};
use ve_engine::{Engine, Phase};
use ve_ui_model::settings::ThemeChoice;

/// The window's state.
pub struct State {
    pub page: Page,
    /// The Query box.
    pub query: TextEdit,
    /// The Query last handed to the Engine, so an edit that changes nothing does nothing.
    pub sent_query: String,
    /// What the Inspector shows.
    pub selection: Option<Selection>,
    pub moment: Moment,
    /// The Span Network totals Traffic over (CONTEXT.md); other pages ignore it.
    pub span: Option<Span>,
    pub theme: ThemeChoice,
    pub settings: crate::pages::settings::SettingsPage,
    /// The newest reading of the Engine.
    pub reading: Reading,
    /// Problems found at startup (Settings, the engine socket), shown in the status strip.
    pub startup_problems: Vec<String>,
    /// `None` in a headless run: scenes fill [`State::reading`] instead.
    pub engine: Option<Arc<Engine>>,
    /// The `table` scene's 200,000 rows (`table::demo`); `None` everywhere else.
    pub table_demo: Option<crate::table::Table>,
    /// The Overview's reading and its Recently modified Query editor.
    pub overview: crate::pages::overview::OverviewState,
    pub browse: crate::pages::browse::BrowseState,
    /// The entry actions' menu, Trash dialog and note.
    pub actions: crate::actions::Actions,
    /// Performance's sample, Processes table and lane.
    pub performance: crate::pages::performance::PerformanceState,
    /// Apps' lists and tables.
    pub apps: crate::pages::apps::AppsState,
    /// The Cleaner's Cleanables, Cleanup Plan and table.
    pub cleaner: crate::pages::cleaner::CleanerState,
    /// The Duplicates arranged by folder, their table and the side kept of each.
    pub duplicates: crate::pages::duplicates::DuplicatesState,
    /// Work's Tasks, Locations and Proposals.
    pub work: crate::pages::work::WorkState,
    /// Network's range, reading, tables and dialog.
    pub network: crate::pages::network::NetworkState,
    /// Live updates were held back at a login start (`host::hold_live_at_login`); the Overview
    /// and the tray offer Start.
    pub live_paused: bool,
}

impl Default for State {
    fn default() -> State {
        State {
            page: Page::Overview,
            query: TextEdit::new(""),
            sent_query: String::new(),
            selection: None,
            moment: Moment::Live,
            span: None,
            theme: ThemeChoice::System,
            settings: Default::default(),
            reading: Reading::default(),
            startup_problems: Vec::new(),
            engine: None,
            table_demo: None,
            overview: Default::default(),
            browse: Default::default(),
            actions: Default::default(),
            performance: Default::default(),
            apps: Default::default(),
            cleaner: Default::default(),
            duplicates: Default::default(),
            work: Default::default(),
            network: Default::default(),
            live_paused: false,
        }
    }
}

impl State {
    /// Every problem the status strip shows: the Engine's, the Query's, then startup's.
    pub fn problems(&self) -> impl Iterator<Item = &String> {
        self.reading.problems.iter().chain(&self.startup_problems)
    }
}

/// The Sync's part of the status strip.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Loading,
    Syncing {
        /// The Locations it reads, by name.
        names: Vec<String>,
        catching_up: bool,
        paused: bool,
        /// Entries read so far, and seconds since it began.
        read: u64,
        seconds: u64,
    },
    Idle,
}

/// One reading of the Engine, taken off the UI thread (a Sync holds the Index's write lock
/// while it applies a batch, and a frame must never wait for it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub stage: Stage,
    /// `Index::oldest_synced`: `None` with no Locations, `Some(None)` before the first Sync ends.
    pub oldest_synced: Option<Option<i64>>,
    pub offline: usize,
    pub unreadable: u64,
    pub entries: u64,
    pub problems: Vec<String>,
    pub tasks_running: usize,
    pub locations: usize,
    /// Performance and Network appear in the rail once they have data (ADR-0015).
    pub has_performance: bool,
    pub has_network: bool,
    pub settings: crate::pages::settings::Reading,
    /// When the reading was taken, Unix seconds.
    pub now: i64,
}

impl Reading {
    /// Reads the Engine now. Takes the Index's read lock: never call it on the UI thread.
    pub fn read(engine: &Engine) -> Reading {
        let shared = &engine.shared;
        let status = shared.status.lock().clone();
        let index = shared.index.read();
        let stage = match &status.phase {
            Phase::LoadingIndex => Stage::Loading,
            Phase::Syncing {
                volumes,
                catching_up,
                started,
            } => {
                let names = volumes
                    .iter()
                    .map(|m| {
                        let named = index.volumes().find(|(_, v)| v.mount == *m).and_then(|(_, v)| v.name.clone());
                        named.unwrap_or_else(|| m.display().to_string())
                    })
                    .collect();
                let kind = if *catching_up {
                    ve_engine::tasks::TaskKind::CatchUp
                } else {
                    ve_engine::tasks::TaskKind::Sync
                };
                Stage::Syncing {
                    names,
                    catching_up: *catching_up,
                    paused: shared.tasks.is_paused(kind),
                    read: shared.progress.entries(),
                    seconds: started.elapsed().as_secs(),
                }
            }
            Phase::Idle => Stage::Idle,
        };
        let mut problems: Vec<String> = status.problems.into_iter().map(|(_, m)| m).collect();
        problems.extend(shared.query_error.lock().clone());
        Reading {
            stage,
            oldest_synced: index.oldest_synced(),
            offline: index.volumes().filter(|(_, v)| !v.online).count(),
            unreadable: shared.progress.unreadable(),
            entries: index.entry_count() as u64,
            problems,
            tasks_running: shared.tasks.running_count(),
            locations: index.volumes().count(),
            has_performance: engine.perf.has_samples(),
            has_network: engine.net.has_samples(),
            settings: crate::pages::settings::Reading::read(engine, &index, chrono::Utc::now().timestamp()),
            now: chrono::Utc::now().timestamp(),
        }
    }
}
