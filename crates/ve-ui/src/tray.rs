//! The tray icon (ADR-0012, from spike #84): primary click or Open shows the window; Launcher
//! opens the Launcher (or closes it when open); Sync now syncs every online Volume; while a login
//! start holds Live updates back, Start starts them; the running Tasks are listed, read-only;
//! while a Task the app started is Paused, the menu says so and offers Run anyway; Proposals
//! shows the window on Work (where agents' Proposals wait, counted in its label; a new one also
//! posts a desktop notification, from `host.rs`); Quit quits.
//! Built before `App::run` and kept alive for as long as the app runs.

use std::cell::RefCell;
use std::sync::Arc;

use resvg::{tiny_skia, usvg};
use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use ve_engine::ui::{Command, Page};

use crate::launcher::{self, Launcher};
use crate::state::State;

const OPEN: &str = "open";
const LAUNCHER: &str = "launcher";
const SYNC_NOW: &str = "sync-now";
const START_LIVE: &str = "start-live";
const TASK: &str = "task";
const PAUSED: &str = "paused";
const RUN_ANYWAY: &str = "run-anyway";
const PROPOSALS: &str = "proposals";
const QUIT: &str = "quit";

/// The app icon, drawn for the tray.
static SVG: &[u8] = include_bytes!("../../../packaging/icons/view-everything.svg");
/// The icon's side in pixels: tray hosts scale it to their own size.
const ICON_SIDE: u32 = 64;

/// What the menu shows besides its fixed items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Shown {
    /// Labels of the running Tasks.
    tasks: Vec<String>,
    /// A Task the app started is Paused because the machine is busy.
    paused: bool,
    /// Proposals waiting for the user.
    waiting: usize,
    /// A login start holds Live updates back.
    live_paused: bool,
}

fn action(id: &str, label: String, enabled: bool) -> TrayItem {
    TrayItem::Action {
        id: id.into(),
        label,
        enabled,
    }
}

/// The menu's text for a Task, kept to one short line.
fn task_text(label: &str) -> String {
    const MAX: usize = 60;
    let line = label.lines().next().unwrap_or_default();
    if line.chars().count() > MAX {
        format!("{}…", line.chars().take(MAX - 1).collect::<String>())
    } else {
        line.to_owned()
    }
}

fn menu(shown: &Shown) -> Vec<TrayItem> {
    let mut menu = vec![
        action(OPEN, "Open View Everything".into(), true),
        action(LAUNCHER, "Launcher".into(), true),
        action(SYNC_NOW, "Sync now".into(), true),
    ];
    if shown.live_paused {
        menu.push(action(START_LIVE, "Live updates paused: Start".into(), true));
    }
    if !shown.tasks.is_empty() {
        menu.push(TrayItem::Separator);
        menu.extend(shown.tasks.iter().map(|t| action(TASK, task_text(t), false)));
    }
    if shown.paused {
        menu.push(action(PAUSED, ve_engine::tasks::PAUSED.into(), false));
        menu.push(action(RUN_ANYWAY, "Run anyway".into(), true));
    }
    let proposals = match shown.waiting {
        0 => "Proposals".to_owned(),
        n => format!("Proposals · {n} waiting"),
    };
    menu.push(TrayItem::Separator);
    menu.push(action(PROPOSALS, proposals, true));
    menu.push(action(QUIT, "Quit".into(), true));
    menu
}

thread_local! {
    /// The tray, while `main` keeps it (the UI thread builds it and runs `poll`).
    static TRAY: RefCell<std::sync::Weak<Tray>> = const { RefCell::new(std::sync::Weak::new()) };
    /// What the menu shows now.
    static SHOWN: RefCell<Shown> = RefCell::new(Shown::default());
}

/// Changes what the menu shows; sets the menu again only when that changed (and there is a tray).
fn show(change: impl FnOnce(&mut Shown)) {
    let menu = SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        let before = shown.clone();
        change(&mut shown);
        (*shown != before).then(|| menu(&shown))
    });
    if let Some(menu) = menu
        && let Some(tray) = TRAY.with(|t| t.borrow().upgrade())
    {
        tray.set_menu(menu);
    }
}

/// Shows Work's state in the menu (from `pages::work::poll`): the running Tasks, whether one is
/// Paused (with Run anyway), and the Proposals waiting.
pub fn show_work(tasks: Vec<String>, paused: bool, waiting: usize) {
    show(|s| {
        s.tasks = tasks;
        s.paused = paused;
        s.waiting = waiting;
    });
}

/// Shows whether a login start holds Live updates back (Start in the menu).
pub fn show_live_paused(paused: bool) {
    show(|s| s.live_paused = paused);
}

/// The app icon as `side` x `side` RGBA pixels, alpha not premultiplied.
fn icon_rgba(side: u32) -> Option<Vec<u8>> {
    let tree = usvg::Tree::from_data(SVG, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(side, side)?;
    let scale = side as f32 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let mut out = Vec::with_capacity(pixmap.data().len());
    for p in pixmap.pixels() {
        let c = p.demultiply();
        out.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Some(out)
}

fn icon() -> Result<TrayIcon, String> {
    icon_rgba(ICON_SIDE)
        .map(|px| TrayIcon::rgba(ICON_SIDE, ICON_SIDE, px))
        .ok_or_else(|| "the app icon could not be drawn".to_owned())
}

fn on_event(event: TrayEvent, app: &AppHandle<State>, launcher: &AppHandle<Launcher>) {
    match event {
        // A Wayland tray host hands over an activation token, so the window may take focus.
        TrayEvent::Activate { token: Some(token) } => app.activate(token),
        TrayEvent::Activate { token: None } => app.open(),
        TrayEvent::Menu(id) if id == OPEN => app.open(),
        TrayEvent::Menu(id) if id == LAUNCHER => launcher::toggle(launcher),
        TrayEvent::Menu(id) if id == SYNC_NOW => app.update(|s, _| {
            if let Some(engine) = &s.engine {
                engine.sync_now();
            }
        }),
        TrayEvent::Menu(id) if id == START_LIVE => app.update(|s, _| crate::host::start_live(s)),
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
        TrayEvent::Menu(id) if id == QUIT => app.quit(),
        _ => {}
    }
}

/// The tray icon, or why there is none (no tray host, a headless run). The caller keeps it; the
/// menu follows Work ([`show_work`]) and the Live updates hold ([`show_live_paused`]) while it does.
pub fn start(app: AppHandle<State>, launcher: AppHandle<Launcher>) -> Result<Arc<Tray>, String> {
    let spec = TraySpec::new(ve_ui_model::APP_ID, ve_ui_model::APP_NAME, icon()?)
        .tooltip(ve_ui_model::APP_NAME)
        .menu(SHOWN.with(|s| menu(&s.borrow())));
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
        let quiet = labels(&menu(&Shown::default()));
        assert!(!quiet.iter().any(|l| l == "Run anyway"));
        assert!(quiet.contains(&"Proposals".to_owned()));
        let busy = labels(&menu(&Shown {
            paused: true,
            waiting: 2,
            ..Shown::default()
        }));
        assert!(busy.contains(&ve_engine::tasks::PAUSED.to_owned()));
        assert!(busy.contains(&"Run anyway".to_owned()));
        assert!(busy.contains(&"Proposals · 2 waiting".to_owned()));
    }

    #[test]
    fn the_menu_offers_start_only_while_live_updates_are_held_and_lists_tasks_on_one_line() {
        assert!(!labels(&menu(&Shown::default())).iter().any(|l| l.contains("Live updates")));
        let long = format!("Sync /home\n{}", "x".repeat(80));
        let held = labels(&menu(&Shown {
            live_paused: true,
            tasks: vec![long, "Hash Duplicates".into()],
            ..Shown::default()
        }));
        assert!(held.contains(&"Live updates paused: Start".to_owned()));
        assert!(held.contains(&"Sync /home".to_owned()));
        assert!(held.contains(&"Hash Duplicates".to_owned()));
        assert_eq!(task_text(&"y".repeat(80)).chars().count(), 60);
    }

    #[test]
    fn the_app_icon_draws_opaque_pixels() {
        let px = icon_rgba(32).expect("the icon draws");
        assert_eq!(px.len(), 32 * 32 * 4);
        assert!(px.chunks(4).any(|p| p[3] == 255));
    }
}
