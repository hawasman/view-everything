//! The tray icon (ADR-0012, from spike #84): primary click or Open shows the window, Proposals
//! shows it on Work (where agents' Proposals wait, counted in its label; a new one also posts a
//! desktop notification, from `host.rs`), Launcher opens the Launcher (or closes it when open), Quit quits.
//! While a Task the app started is Paused, the menu says so and offers Run anyway.
//! Built before `App::run` and kept alive for as long as the app runs.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use ve_engine::ui::{Command, Page};

use crate::launcher::{self, Launcher};
use crate::state::State;

const OPEN: &str = "open";
const PROPOSALS: &str = "proposals";
const PAUSED: &str = "paused";
const RUN_ANYWAY: &str = "run-anyway";
const LAUNCHER: &str = "launcher";
const QUIT: &str = "quit";

fn action(id: &str, label: String, enabled: bool) -> TrayItem {
    TrayItem::Action {
        id: id.into(),
        label,
        enabled,
    }
}

/// The menu, with what Work shows: whether a Task is Paused, and the Proposals waiting.
fn menu(paused: bool, waiting: usize) -> Vec<TrayItem> {
    let mut menu = vec![action(OPEN, "Open View Everything".into(), true)];
    if paused {
        menu.push(action(PAUSED, ve_engine::tasks::PAUSED.into(), false));
        menu.push(action(RUN_ANYWAY, "Run anyway".into(), true));
    }
    let proposals = match waiting {
        0 => "Proposals".to_owned(),
        n => format!("Proposals · {n} waiting"),
    };
    menu.push(action(PROPOSALS, proposals, true));
    menu.push(action(LAUNCHER, "Launcher".into(), true));
    menu.push(TrayItem::Separator);
    menu.push(action(QUIT, "Quit".into(), true));
    menu
}

thread_local! {
    /// The tray, while `main` keeps it (the UI thread builds it and runs `poll`).
    static TRAY: RefCell<std::sync::Weak<Tray>> = const { RefCell::new(std::sync::Weak::new()) };
    /// What the menu shows now: Paused, Proposals waiting.
    static SHOWN: Cell<(bool, usize)> = const { Cell::new((false, 0)) };
}

/// Shows Work's state in the menu (from `pages::work::poll`): a Paused Task with Run anyway,
/// and the Proposals waiting. Does nothing without a tray, or when nothing changed.
pub fn show_work(paused: bool, waiting: usize) {
    if SHOWN.replace((paused, waiting)) == (paused, waiting) {
        return;
    }
    if let Some(tray) = TRAY.with(|t| t.borrow().upgrade()) {
        tray.set_menu(menu(paused, waiting));
    }
}

/// A plain 32x32 mark: a ground-coloured square in a light frame. Rune's tray takes pixels, and
/// rasterising the app's SVG icon waits for the Cutover's packaging (#105).
fn icon() -> TrayIcon {
    let side = 32u32;
    let mut px = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let edge = x < 3 || y < 3 || x >= side - 3 || y >= side - 3;
            px.extend_from_slice(if edge { &[240, 240, 240, 255] } else { &[20, 20, 20, 255] });
        }
    }
    TrayIcon::rgba(side, side, px)
}

fn on_event(event: TrayEvent, app: &AppHandle<State>, launcher: &AppHandle<Launcher>) {
    match event {
        // A Wayland tray host hands over an activation token, so the window may take focus.
        TrayEvent::Activate { token: Some(token) } => app.activate(token),
        TrayEvent::Activate { token: None } => app.open(),
        TrayEvent::Menu(id) if id == OPEN => app.open(),
        TrayEvent::Menu(id) if id == PROPOSALS => {
            app.update(|s, _| {
                let _ = crate::commands::run(s, Command::Open(Page::Work));
            });
            app.open();
        }
        TrayEvent::Menu(id) if id == RUN_ANYWAY => app.update(|s, _| {
            if let Some(engine) = &s.engine {
                engine.shared.tasks.run_anyway_all();
            }
        }),
        TrayEvent::Menu(id) if id == LAUNCHER => launcher::toggle(launcher),
        TrayEvent::Menu(id) if id == QUIT => app.quit(),
        _ => {}
    }
}

/// The tray icon, or why there is none (no tray host, a headless run). The caller keeps it; the
/// menu follows Work ([`show_work`]) while it does.
pub fn start(app: AppHandle<State>, launcher: AppHandle<Launcher>) -> Result<Arc<Tray>, String> {
    let (paused, waiting) = SHOWN.get();
    let spec = TraySpec::new(ve_ui_model::APP_ID, ve_ui_model::APP_NAME, icon())
        .tooltip(ve_ui_model::APP_NAME)
        .menu(menu(paused, waiting));
    let tray = Arc::new(Tray::new(spec, move |e| on_event(e, &app, &launcher)).map_err(|e| e.to_string())?);
    TRAY.with(|t| *t.borrow_mut() = Arc::downgrade(&tray));
    Ok(tray)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(menu: &[TrayItem]) -> Vec<String> {
        menu.iter()
            .filter_map(|i| match i {
                TrayItem::Action { label, .. } => Some(label.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_menu_offers_run_anyway_only_while_a_task_is_paused_and_counts_proposals() {
        let quiet = labels(&menu(false, 0));
        assert!(!quiet.iter().any(|l| l == "Run anyway"));
        assert!(quiet.contains(&"Proposals".to_owned()));
        let busy = labels(&menu(true, 2));
        assert!(busy.contains(&ve_engine::tasks::PAUSED.to_owned()));
        assert!(busy.contains(&"Run anyway".to_owned()));
        assert!(busy.contains(&"Proposals · 2 waiting".to_owned()));
    }
}
