//! The tray icon (ADR-0012, from spike #84): primary click or Open shows the window, Proposals
//! shows it on Work (where agents' Proposals wait; a new one also posts a desktop notification),
//! Launcher opens the Launcher (or closes it when open), Quit quits.
//! Built before `App::run` and kept alive for as long as the app runs.

use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use ve_engine::ui::{Command, Page};

use crate::launcher::{self, Launcher};
use crate::state::State;

const OPEN: &str = "open";
const PROPOSALS: &str = "proposals";
const LAUNCHER: &str = "launcher";
const QUIT: &str = "quit";

fn menu() -> Vec<TrayItem> {
    vec![
        TrayItem::Action {
            id: OPEN.into(),
            label: "Open View Everything".into(),
            enabled: true,
        },
        TrayItem::Action {
            id: PROPOSALS.into(),
            label: "Proposals".into(),
            enabled: true,
        },
        TrayItem::Action {
            id: LAUNCHER.into(),
            label: "Launcher".into(),
            enabled: true,
        },
        TrayItem::Separator,
        TrayItem::Action {
            id: QUIT.into(),
            label: "Quit".into(),
            enabled: true,
        },
    ]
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
        TrayEvent::Menu(id) if id == LAUNCHER => launcher::toggle(launcher),
        TrayEvent::Menu(id) if id == QUIT => app.quit(),
        _ => {}
    }
}

/// The tray icon, or why there is none (no tray host, a headless run).
pub fn start(app: AppHandle<State>, launcher: AppHandle<Launcher>) -> Result<Tray, String> {
    let spec = TraySpec::new(ve_ui_model::APP_ID, ve_ui_model::APP_NAME, icon())
        .tooltip(ve_ui_model::APP_NAME)
        .menu(menu());
    Tray::new(spec, move |e| on_event(e, &app, &launcher)).map_err(|e| e.to_string())
}
