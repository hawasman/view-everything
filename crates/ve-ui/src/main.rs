//! `view-everything-rune`: the View Everything window on Rune (ADR-0018), built beside ve-app
//! until Cutover (#105). One window: the shell (title bar with the Query, rail, Inspector,
//! Timeline dock, status strip) around one page at a time (`pages`), driven by the same command
//! list as ve-app (`ve_engine::ui`), from its own keys and from `ve ui`.
//!
//! `view-everything-rune --snap out.png --tree tree.json --scene browse` draws a page headless,
//! with no Engine (see `scenes`).

// Release builds on Windows are GUI apps without a console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod commands;
mod controls;
mod hooks;
mod host;
mod keys;
mod pages;
mod remote_form;
mod scenes;
mod shell;
mod state;
mod table;
// The tokens and parts every page draws with; pages that later Waves add use the rest.
#[allow(dead_code)]
mod theme;
mod trace;
mod tray;
#[allow(dead_code)]
mod widgets;

use rune::{App, AppSpec, WindowOptions};
use ve_ui_model::settings::{self, Settings};

use crate::state::State;

/// Our flag: start with the tray icon only (a login start). The rest go to Rune.
const HIDDEN: &str = "--hidden";

/// Splits our own `--hidden` from the arguments meant for Rune (`--snap`, `--tree`, ...).
fn split_args(args: impl IntoIterator<Item = String>) -> (bool, Vec<String>) {
    let mut hidden = false;
    let rest = args
        .into_iter()
        .filter(|a| {
            let ours = a == HIDDEN;
            hidden |= ours;
            !ours
        })
        .collect();
    (hidden, rest)
}

fn main() {
    let (hidden, rune_args) = split_args(std::env::args().skip(1));
    // The portal and the window manager match the window to the app's desktop file by this id.
    rune::set_app_id(ve_ui_model::APP_ID);
    let headless = rune::is_headless();
    let login = hidden || ve_ui_model::autostart::started_at_login();

    let mut problems = Vec::new();
    let listener = if headless {
        None
    } else {
        host::single_instance(login, &mut problems)
    };
    let settings = Settings::load().unwrap_or_else(|e| {
        problems.push(format!("Settings ignored: {e}"));
        Settings::default()
    });
    let categories = settings::load_categories().unwrap_or_else(|e| {
        problems.push(format!("Category overrides ignored: {e}"));
        ve_core::CategoryMap::builtin()
    });

    let spec = AppSpec {
        scenes: scenes::SCENES,
        setup: Some(hooks::setup),
        poll: Some(hooks::poll),
        ..AppSpec::new(ve_ui_model::APP_NAME, theme::WINDOW, State::default, shell::view)
    };
    let mut app = App::new(spec)
        .args(rune_args)
        .titlebar(shell::titlebar::spec())
        .color_scheme(theme::scheme(settings.theme))
        .window_options(WindowOptions::default().min_size(theme::WINDOW_MIN))
        .on_key_capture(keys::capture);
    if trace::enabled() {
        app = app.on_frame_encoded(trace::frame);
    }
    let handle = app.handle();

    // A headless run draws its scene: no Engine, no socket, no tray.
    let engine = (!headless).then(|| {
        let sampler = host::Sampler::default();
        let engine = host::start_engine(&settings, categories, sampler.repaint());
        sampler.run(engine.clone(), handle.clone());
        if let Some(listener) = listener {
            host::serve(listener, engine.clone(), handle.clone());
        }
        engine
    });
    let tray = if headless {
        None
    } else {
        tray::start(handle.clone()).inspect_err(|e| eprintln!("No tray icon: {e}")).ok()
    };
    // Closing the window keeps the app in the tray only when there is a tray to reopen it from.
    if tray.is_some() && settings.keep_in_tray {
        app = app.keep_running();
        if login {
            app = app.windowless();
        }
    }

    let theme = settings.theme;
    let has_tray = tray.is_some();
    let shared = engine.clone();
    app.init(move || State {
        theme,
        settings: pages::settings::SettingsPage::new(settings.clone(), has_tray, shared.as_ref().map(|_| handle.clone())),
        engine: shared.clone(),
        startup_problems: problems.clone(),
        ..State::default()
    })
    .run();

    // Quitting by any path saves the Index; the tray icon goes first, as the save can take seconds.
    drop(tray);
    if let Some(engine) = engine {
        engine.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_is_ours_and_the_rest_goes_to_rune() {
        let args = ["--snap", "a.png", "--hidden", "--settle"].map(String::from);
        let (hidden, rest) = split_args(args);
        assert!(hidden);
        assert_eq!(rest, ["--snap", "a.png", "--settle"]);
        assert!(!split_args(["--settle".to_owned()]).0);
    }
}
