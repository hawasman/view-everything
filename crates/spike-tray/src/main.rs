//! Throwaway spike (#84): close to tray, reopen from the tray menu, start hidden at login, with a
//! Rune window.
//!
//! - Closing the window keeps the app running (`App::keep_running`); the tray icon stays.
//! - The tray's primary click, or its menu's "Open View Everything", shows the window again.
//! - The menu's "Start at login" check writes or removes Rune's login item
//!   (`rune::login_item`, an XDG autostart entry on Linux) whose launch line carries `--hidden`.
//! - `--hidden` starts with no window (`App::windowless`), only the tray icon.
//!
//! Every tray event and window change is printed to stderr, so a run in the UI sandbox can be
//! checked from its `app.log`. Cutover (#105) deletes this crate.

use std::sync::{Arc, OnceLock};

use rune::login_item::{self, LoginItemOptions, LoginItemStatus};
use rune::tok::{self, radius, space, type_};
use rune::{App, AppHandle, AppSpec, Cx, El, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, col, text};

/// The flag the login item launches with: start with the tray icon only.
const HIDDEN: &str = "--hidden";
/// Login item and tray id; distinct from the shipping app's, so the spike never touches its entry.
const APP_ID: &str = "io.github.hawasman.view-everything-spike-tray";
const TITLE: &str = "View Everything (tray spike)";

const OPEN: &str = "open";
const LOGIN: &str = "login";
const QUIT: &str = "quit";

#[derive(Default)]
struct State;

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

fn login_options() -> LoginItemOptions {
    LoginItemOptions::new().app_id(APP_ID).display_name("View Everything").arg(HIDDEN)
}

fn menu(start_at_login: bool) -> Vec<TrayItem> {
    vec![
        TrayItem::Action {
            id: OPEN.into(),
            label: "Open View Everything".into(),
            enabled: true,
        },
        TrayItem::Check {
            id: LOGIN.into(),
            label: "Start at login".into(),
            enabled: true,
            checked: start_at_login,
        },
        TrayItem::Separator,
        TrayItem::Action {
            id: QUIT.into(),
            label: "Quit".into(),
            enabled: true,
        },
    ]
}

/// A plain 32x32 icon in the accent colour: the spike ships no artwork.
fn icon() -> TrayIcon {
    let side = 32u32;
    let mut px = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let edge = x < 3 || y < 3 || x >= side - 3 || y >= side - 3;
            px.extend_from_slice(if edge { &[255, 255, 255, 255] } else { &[40, 110, 230, 255] });
        }
    }
    TrayIcon::rgba(side, side, px)
}

fn on_tray(event: TrayEvent, app: &AppHandle<State>, tray: &OnceLock<Tray>) {
    eprintln!("spike-tray: tray event {event:?}");
    match event {
        // A Wayland tray host hands over an activation token, so the window may take focus.
        TrayEvent::Activate { token: Some(token) } => app.activate(token),
        TrayEvent::Activate { token: None } => app.open(),
        TrayEvent::Menu(id) if id == OPEN => app.open(),
        TrayEvent::Menu(id) if id == QUIT => app.quit(),
        TrayEvent::Menu(id) if id == LOGIN => {
            // Runs on the tray's own thread, never the UI thread: the login item touches files.
            let options = login_options();
            let want = !login_item::status_with(&options).is_enabled();
            let now = login_item::set_enabled_with(want, &options);
            eprintln!("spike-tray: start at login -> {now:?}");
            let enabled = matches!(now, Ok(LoginItemStatus::Enabled));
            if let Some(tray) = tray.get() {
                tray.set_menu(menu(enabled));
            }
        }
        _ => {}
    }
}

fn view(_: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(cx.system_dark());
    col().w_full().h_full().padding(space::S6).gap(space::S3).fill(t.bg).child(
        col()
            .key("card")
            .w_full()
            .gap(space::S3)
            .padding(space::S6)
            .radius(radius::LG)
            .fill(t.card)
            .border(1.0, t.card_border)
            .child(text("View Everything").key("title").font(type_::TITLE).color(t.text))
            .child(
                text("Closing this window keeps it running in the tray.")
                    .key("hint")
                    .font(type_::BODY)
                    .color(t.text_secondary),
            )
            .child(
                text("Open it again from the tray icon or its menu.")
                    .key("hint2")
                    .font(type_::BODY)
                    .color(t.text_secondary),
            ),
    )
}

fn main() {
    let (hidden, rune_args) = split_args(std::env::args().skip(1));
    let mut app = App::new(AppSpec::new(TITLE, (460.0, 220.0), State::default, view))
        .args(rune_args)
        .keep_running();
    if hidden {
        app = app.windowless();
    }
    // Headless tooling (`--snap`, `--tree`) renders the view only: no tray, no login item.
    let _tray = if rune::is_headless() {
        None
    } else {
        let handle = app.handle();
        let cell = Arc::new(OnceLock::new());
        let slot = cell.clone();
        let start_at_login = login_item::status_with(&login_options()).is_enabled();
        let spec = TraySpec::new(APP_ID, "View Everything", icon())
            .tooltip("View Everything")
            .menu(menu(start_at_login));
        match Tray::new(spec, move |e| on_tray(e, &handle, &slot)) {
            Ok(tray) => {
                eprintln!("spike-tray: tray up (hidden start: {hidden}, start at login: {start_at_login})");
                let _ = cell.set(tray);
                Some(cell)
            }
            Err(e) => {
                eprintln!("spike-tray: no tray: {e}");
                None
            }
        }
    };
    app.run();
    eprintln!("spike-tray: quit");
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

    #[test]
    fn the_login_item_starts_hidden() {
        assert_eq!(login_options().launch_args(), [HIDDEN]);
    }

    #[test]
    fn the_menu_shows_the_login_state() {
        let checked = |m: Vec<TrayItem>| {
            m.into_iter().find_map(|i| match i {
                TrayItem::Check { checked, .. } => Some(checked),
                _ => None,
            })
        };
        assert_eq!(checked(menu(true)), Some(true));
        assert_eq!(checked(menu(false)), Some(false));
    }
}
