//! `view-everything`: the View Everything window on Rune (ADR-0018). The main window: the shell
//! (title bar with the Query, rail, Inspector, Timeline dock, status strip) around one page at a
//! time (`pages`), driven by the command list of `ve_engine::ui`, from its own keys and from
//! `ve ui`; beside it the Launcher (`launcher`), which the global shortcut, the tray and
//! `--launcher` open.
//!
//! `view-everything --snap out.png --tree tree.json --scene browse` draws a page headless, with
//! no Engine (see `scenes`); `--window launcher --scene launcher` draws the Launcher.

// Release builds on Windows are GUI apps without a console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod commands;
mod controls;
mod hooks;
mod host;
mod keys;
mod launcher;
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

/// Our flag: start with the tray icon only (a login start, `autostart::LOGIN_FLAG`). The rest go
/// to Rune.
const HIDDEN: &str = ve_ui_model::autostart::LOGIN_FLAG;
/// Our flag: open the Launcher (the running app's, else this one's once it starts).
const LAUNCHER: &str = "--launcher";
/// Our flag: skip asking for administrator rights on Windows (the Volume is then walked, not read
/// from its Master File Table). Taken, and ignored, elsewhere.
const NO_ELEVATE: &str = "--no-elevate";

/// The command line: our own flags, and the arguments meant for Rune (`--snap`, `--tree`, ...).
#[derive(Debug, Default, PartialEq)]
struct Flags {
    hidden: bool,
    launcher: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    no_elevate: bool,
    rune: Vec<String>,
}

fn split_args(args: impl IntoIterator<Item = String>) -> Flags {
    let mut flags = Flags::default();
    for a in args {
        match a.as_str() {
            // The login entries written before 0.3 pass `--login`.
            HIDDEN | ve_ui_model::autostart::OLD_LOGIN_FLAG => flags.hidden = true,
            LAUNCHER => flags.launcher = true,
            NO_ELEVATE => flags.no_elevate = true,
            _ => flags.rune.push(a),
        }
    }
    flags
}

/// `--launcher` with the app running: asks it to open its Launcher and exits. With none running
/// (nothing answers on the engine socket), returns, and this launch starts the app in the tray
/// and opens its own Launcher.
fn ask_running_app_for_launcher() {
    use ve_engine::socket::{self, Client};
    let Some(path) = socket::path() else { return };
    match Client::connect(&path).and_then(|mut app| app.call("launcher", Default::default())) {
        Ok(_) => std::process::exit(0),
        Err(e) if e.is_not_running() => {}
        // Something answers (another version, a hung app): not a case for "not running".
        Err(e) => {
            eprintln!("View Everything is running but did not open its Launcher: {e}");
            std::process::exit(1)
        }
    }
}

fn main() {
    let flags = split_args(std::env::args().skip(1));
    // The portal and the window manager match the window to the app's desktop file by this id.
    rune::set_app_id(ve_ui_model::APP_ID);
    let headless = rune::is_headless();
    #[cfg(windows)]
    if !headless && !flags.no_elevate && !ve_scan::is_elevated() {
        // Ok(true): an elevated copy is starting and takes over. Declined or failed: carry on
        // without elevation and walk the folders instead.
        if let Ok(true) = ve_scan::relaunch_elevated() {
            return;
        }
    }
    if flags.launcher && !headless {
        ask_running_app_for_launcher();
    }
    let login = flags.hidden || flags.launcher;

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
    let launcher_categories = categories.clone();

    let spec = AppSpec {
        scenes: scenes::SCENES,
        setup: Some(hooks::setup),
        poll: Some(hooks::poll),
        ..AppSpec::new(ve_ui_model::APP_NAME, theme::WINDOW, State::default, shell::view)
    };
    let mut app = App::new(spec)
        .args(flags.rune)
        .titlebar(shell::titlebar::spec())
        .color_scheme(theme::scheme(settings.theme))
        .window_options(WindowOptions::default().min_size(theme::WINDOW_MIN))
        .on_key_capture(keys::capture)
        // Back from the desktop's shortcut settings: say what the shortcut opens now.
        .on_focus(|s: &mut State, focused, _| {
            if focused {
                s.settings.recheck_shortcut();
            }
        });
    if trace::enabled() {
        app = app.on_frame_encoded(trace::frame);
    }
    let handle = app.handle();

    // A headless run draws its scene: no Engine, no socket, no tray, no shortcut.
    let hold_live = !headless && host::hold_live_at_login(&settings, flags.hidden);
    let engine = (!headless).then(|| {
        let sampler = host::Sampler::default();
        let engine = host::start_engine(&settings, categories, hold_live, sampler.repaint());
        sampler.run(engine.clone(), handle.clone());
        pages::overview::start(engine.clone(), handle.clone());
        pages::cleaner::start(engine.clone(), handle.clone());
        pages::duplicates::start(engine.clone(), handle.clone());
        engine
    });
    let (launcher, _) = app.window(launcher::window(
        settings.theme,
        launcher_categories,
        engine.clone(),
        handle.clone(),
    ));
    if let (Some(engine), Some(listener)) = (&engine, listener) {
        host::serve(listener, engine.clone(), handle.clone(), launcher.clone());
    }
    let tray = if headless {
        None
    } else {
        let main = handle.clone();
        launcher::bind_shortcut(&settings.launcher_shortcut, launcher.clone(), false, move |status| {
            main.update(move |s: &mut State, _| s.settings.shortcut_reported(status));
        });
        tray::show_live_paused(hold_live);
        tray::start(handle.clone(), launcher.clone())
            .inspect_err(|e| eprintln!("No tray icon: {e}"))
            .ok()
    };
    if flags.launcher && !headless {
        launcher::toggle(&launcher);
    }
    // Closing the window keeps the app in the tray only when there is a tray to reopen it from.
    // A login start (or `--launcher` with no app running) waits in the tray until the window is
    // opened; with no tray to wait in, the window opens.
    if tray.is_some() {
        if settings.keep_in_tray {
            app = app.keep_running();
        }
        if login {
            app = app.windowless();
        }
    }

    let theme = settings.theme;
    let has_tray = tray.is_some();
    let shared = engine.clone();
    app.init(move || State {
        theme,
        settings: match &shared {
            Some(_) => pages::settings::SettingsPage::new(settings.clone(), has_tray, Some(handle.clone())).with_launcher(launcher.clone()),
            None => pages::settings::SettingsPage::new(settings.clone(), has_tray, None),
        },
        engine: shared.clone(),
        startup_problems: problems.clone(),
        live_paused: hold_live,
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
    fn hidden_and_launcher_are_ours_and_the_rest_goes_to_rune() {
        let args = ["--snap", "a.png", "--hidden", "--settle", "--launcher"].map(String::from);
        let flags = split_args(args);
        assert!(flags.hidden && flags.launcher);
        assert_eq!(flags.rune, ["--snap", "a.png", "--settle"]);
        assert_eq!(
            split_args(["--settle".to_owned()]),
            Flags {
                rune: vec!["--settle".into()],
                ..Flags::default()
            }
        );
    }

    #[test]
    fn an_old_login_entry_starts_hidden_and_no_elevate_never_reaches_rune() {
        let flags = split_args(["--login", "--no-elevate"].map(String::from));
        assert!(flags.hidden && flags.no_elevate);
        assert!(flags.rune.is_empty());
    }
}
