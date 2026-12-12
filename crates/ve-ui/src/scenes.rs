//! The headless scenes (`--scene NAME`): one per page, named as `ve ui open` names it, with a
//! fixed Engine reading in place of an Engine, so `--snap` draws the same window every run.
//! `syncing` shows a Sync running.

use ve_engine::ui::Page;

use crate::state::{Reading, Stage, State};

/// A fixed clock: 2025-12-10 21:33:20 UTC.
const NOW: i64 = 1_765_402_400;

fn idle() -> Reading {
    Reading {
        stage: Stage::Idle,
        oldest_synced: Some(Some(NOW - 240)),
        entries: 2_468_013,
        locations: 2,
        now: NOW,
        ..Reading::default()
    }
}

fn on(s: &mut State, page: Page) {
    s.page = page;
    s.reading = idle();
}

/// A scene: its `--scene` name and how it sets the window up.
pub type Scene = (&'static str, fn(&mut State));

pub const SCENES: &[Scene] = &[
    ("overview", |s| {
        on(s, Page::Overview);
        crate::pages::overview::scene(s);
    }),
    // A login start that held Live updates back: the Overview offers Start.
    ("overview-live-paused", |s| {
        on(s, Page::Overview);
        crate::pages::overview::scene(s);
        s.live_paused = true;
    }),
    ("browse", |s| {
        on(s, Page::Browse);
        crate::pages::browse::scene(s);
    }),
    ("cleaner", |s| {
        on(s, Page::Cleaner);
        crate::pages::cleaner::scene(s);
    }),
    ("duplicates", |s| {
        on(s, Page::Duplicates);
        crate::pages::duplicates::scene(s);
    }),
    ("performance", |s| {
        on(s, Page::Performance);
        crate::pages::performance::scene(s);
    }),
    ("network", |s| {
        on(s, Page::Network);
        crate::pages::network::scene(s);
    }),
    ("apps", |s| {
        on(s, Page::Apps);
        crate::pages::apps::scene(s);
    }),
    ("work", |s| {
        on(s, Page::Work);
        crate::pages::work::scene(s);
    }),
    // Work with the waiting Proposal open (#101).
    ("work-proposal", |s| {
        on(s, Page::Work);
        crate::pages::work::scene_proposal(s);
    }),
    ("settings", |s| {
        on(s, Page::Settings);
        crate::pages::settings::scene(s);
    }),
    // The shared table over 200,000 rows (#88), under Browse's body until Browse lists Entries.
    ("table", |s| {
        on(s, Page::Browse);
        s.table_demo = Some(crate::table::demo::table(crate::table::demo::ROWS));
    }),
    ("syncing", |s| {
        on(s, Page::Overview);
        s.reading.stage = Stage::Syncing {
            names: vec!["Data".into()],
            catching_up: false,
            paused: false,
            read: 1_300_000,
            seconds: 42,
        };
        s.reading.tasks_running = 1;
    }),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_a_scene_named_as_ve_ui_names_it() {
        for page in Page::ALL {
            let (_, set) = SCENES
                .iter()
                .find(|(name, _)| *name == page.name())
                .unwrap_or_else(|| panic!("no scene for {}", page.name()));
            let mut s = State::default();
            set(&mut s);
            assert_eq!(s.page, page);
        }
    }
}
