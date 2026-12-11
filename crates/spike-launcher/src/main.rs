//! Throwaway spike (#85): the Launcher as a borderless, always-on-top Rune window that the
//! global shortcut opens over other windows, taking focus; Esc closes it.
//!
//! Two windows: "View Everything (Launcher spike)", an ordinary window that names the shortcut
//! and counts the Launcher's opens, and the Launcher, hidden until the shortcut is pressed.
//! The shortcut is ve-ui-model's default (`Alt+Space`, read by `hotkey::Keys` as ve-app reads
//! it), or `VE_LAUNCHER_SHORTCUT`. Rune binds it: the GlobalShortcuts portal on Wayland (and for
//! an X11 window in a Wayland session), a passive key grab on X11, `RegisterHotKey` on Windows,
//! Carbon on macOS. Every open, focus change and close is printed to stderr, for the sandbox's
//! `app.log`. Cutover (#105) deletes this crate.

use rune::tok::{self, radius, space, type_};
use rune::{
    Align, App, AppHandle, AppSpec, Cx, DisplayTarget, El, Key, KeyEvent, OverlayPlacement, ScreenEdge, Shortcut, ShortcutError, TextEdit,
    Tx, Waker, WindowOptions, WindowSpec, col, el, text, text_input,
};
use std::thread;
use std::time::{Duration, Instant};
use ve_ui_model::hotkey::{self, Keys};

/// The id the desktop keeps the binding under, as ve-app's portal binding names it.
const SHORTCUT_ID: &str = "launcher";

/// The Launcher window's size, in points.
const LAUNCHER_SIZE: (f32, f32) = (640.0, 72.0);

/// The ordinary window the Launcher opens over.
#[derive(Default)]
struct Home {
    /// The shortcut as Rune was asked for it, e.g. `alt+space`.
    trigger: String,
    /// What came of asking the desktop for it.
    status: String,
    /// How many times the shortcut opened the Launcher.
    opens: u32,
    /// Set by `main`; `None` only in `Home::default`, which `main` replaces.
    me: Option<AppHandle<Home>>,
    launcher: Option<AppHandle<Launcher>>,
}

#[derive(Default)]
struct Launcher {
    query: TextEdit,
    /// Whether the window has held focus since it last opened: losing focus closes it only
    /// then. A freshly mapped X11 window reports a focus loss before it gains focus.
    had_focus: bool,
    /// Absent in tests, which have no running app.
    me: Option<AppHandle<Launcher>>,
    home: Option<AppHandle<Home>>,
}

/// The shortcut Rune is asked for: `VE_LAUNCHER_SHORTCUT` or the Settings default, read by the
/// same parser as ve-app's, written the way Rune parses accelerators (`alt+space`).
fn trigger() -> Result<String, String> {
    let text = std::env::var("VE_LAUNCHER_SHORTCUT").unwrap_or_else(|_| hotkey::DEFAULT.to_owned());
    Keys::parse(&text).map(|keys| keys.to_string().to_ascii_lowercase())
}

/// The shortcut's handler: shows the Launcher at the top of the primary display and gives it
/// the keyboard. A Wayland activation token (the portal's, when it sends one) lets the
/// compositor hand over focus; without one `open` raises and activates it.
fn open_launcher(s: &mut Launcher, tx: &mut Tx) {
    let Some(me) = &s.me else { return };
    let token = tx.activation_token().map(str::to_owned).or_else(x11_token);
    eprintln!("launcher: shortcut pressed (activation token: {})", token.is_some());
    s.query.clear();
    s.query.focused = true;
    s.had_focus = false;
    me.place(
        DisplayTarget::Primary,
        OverlayPlacement::Edge {
            edge: ScreenEdge::Top,
            margin: 160.0,
            align: Align::Center,
            inset: 0.0,
        },
    );
    match token {
        Some(token) => me.activate(token),
        None => me.open(),
    }
    if let Some(home) = &s.home {
        home.update(|h, _| h.opens += 1);
    }
}

/// Asks the desktop for the shortcut once the windows run. Off the UI thread: on Wayland the
/// portal may show a consent dialog, and Rune's startup registration
/// (`App::global_shortcut_named`) waits for its answer before showing any window.
fn bind_shortcut(s: &mut Home, _: Waker) {
    let (Some(home), Some(launcher)) = (s.me.clone(), s.launcher.clone()) else {
        return;
    };
    if rune::is_headless() {
        return;
    }
    let trigger = s.trigger.clone();
    thread::Builder::new()
        .name("launcher-shortcut".into())
        .spawn(move || {
            let shortcut: Shortcut = match trigger.parse() {
                Ok(shortcut) => shortcut,
                Err(e) => return home.update(move |h, _| h.status = format!("Rune cannot read {trigger}: {e}")),
            };
            let started = Instant::now();
            let result = loop {
                match launcher.register_shortcut_named(shortcut.clone(), SHORTCUT_ID, "Open the View Everything Launcher", open_launcher) {
                    // The Launcher's host starts with the event loop; wait for it.
                    Err(ShortcutError::NotRunning) if started.elapsed() < Duration::from_secs(5) => {
                        thread::sleep(Duration::from_millis(50))
                    }
                    result => break result,
                }
            };
            let status = match result {
                Ok(_) => format!("Press {trigger} to open the Launcher"),
                Err(e) => format!("The desktop gave no shortcut: {e}"),
            };
            eprintln!("launcher: {status} ({} ms)", started.elapsed().as_millis());
            home.update(move |h, _| h.status = status);
        })
        .expect("spawn shortcut thread");
}

/// An activation token for an X11 window, which a key-grab shortcut comes without.
///
/// Rune limitation: Rune's X11 shortcut listener passes the key press's server time nowhere,
/// and `AppHandle::open` asks for focus with `_NET_ACTIVE_WINDOW` at `CurrentTime`, which KWin's
/// focus-stealing prevention refuses while another X11 window has newer user activity: the
/// Launcher then shows on top but the keys stay with the other window. `AppHandle::activate`
/// takes a `DESKTOP_STARTUP_ID` and sends its `_TIME` stamp instead, so this makes one with the
/// server's current time (just after the press). Only for an X11 window: with
/// `WAYLAND_DISPLAY` set the window is a Wayland one and the portal sends its own token.
#[cfg(target_os = "linux")]
fn x11_token() -> Option<String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) {
        return None;
    }
    x11_time().map(|time| format!("view-everything-launcher_TIME{time}"))
}

#[cfg(not(target_os = "linux"))]
fn x11_token() -> Option<String> {
    None
}

/// The X server's current time: the stamp of a property change on a window of our own.
#[cfg(target_os = "linux")]
fn x11_time() -> Option<u32> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;

    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let window = conn.generate_id().ok()?;
    let aux = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    conn.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &aux)
        .ok()?;
    conn.change_property8(PropMode::APPEND, window, AtomEnum::WM_NAME, AtomEnum::STRING, &[])
        .ok()?;
    conn.flush().ok()?;
    loop {
        if let Event::PropertyNotify(e) = conn.wait_for_event().ok()? {
            let _ = conn.destroy_window(window);
            let _ = conn.flush();
            return Some(e.time);
        }
    }
}

/// Hides the Launcher. The focus loss the hiding brings is then not a reason to close again.
fn close(s: &mut Launcher, why: &str, tx: &mut Tx) {
    s.had_focus = false;
    eprintln!("launcher: closed by {why}");
    tx.close_window();
}

fn launcher_view(s: &Launcher, cx: &mut Cx<Launcher>) -> El {
    let t = tok::theme(cx.system_dark());
    let field = text_input(&s.query, type_::BODY.lh(26.0))
        .key("query")
        .label("Find Entries by name")
        .single_line()
        .grow(1.0)
        .color(t.text)
        .placeholder("Find Entries by name", t.text_secondary)
        .on_edit(|s: &mut Launcher| &mut s.query)
        .on_input_key(|s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key != Key::Escape {
                return false;
            }
            close(s, "Esc", tx);
            true
        })
        .on_submit(|s: &mut Launcher, tx: &mut Tx| close(s, "Enter", tx));
    col()
        .key("launcher")
        .w_full()
        .h_full()
        .padding(space::S3)
        .radius(radius::LG)
        .fill(t.card)
        .border(1.0, t.card_border)
        .child(field)
}

fn home_view(s: &Home, cx: &mut Cx<Home>) -> El {
    let t = tok::theme(cx.system_dark());
    let opens = match s.opens {
        1 => "The Launcher opened once".to_owned(),
        n => format!("The Launcher opened {n} times"),
    };
    col()
        .w_full()
        .h_full()
        .padding(space::S6)
        .gap(space::S3)
        .fill(t.bg)
        .child(text("Launcher spike").key("title").font(type_::SECTION).color(t.text_secondary))
        .child(text(s.status.as_str()).key("status").font(type_::TITLE).color(t.text))
        .child(text(opens.as_str()).key("opens").font(type_::BODY).color(t.text))
        .child(el())
}

fn main() {
    let trigger = match trigger() {
        Ok(trigger) => trigger,
        Err(e) => {
            eprintln!("launcher: {e}");
            std::process::exit(2);
        }
    };
    // The portal grants a global shortcut only to an app whose desktop file it finds: Rune
    // registers this id with it (as ve-app does), and the package installs `<APP_ID>.desktop`.
    rune::set_app_id(ve_ui_model::APP_ID);
    eprintln!("launcher: asking for {trigger}");
    rune::run_windows(move |_| {
        let home = App::new(AppSpec {
            setup: Some(bind_shortcut),
            ..AppSpec::new("View Everything (Launcher spike)", (520.0, 240.0), Home::default, home_view)
        });
        // Not `windowless`: the window is made hidden at launch (`visible(false)`; Wayland
        // defers it to the first open). Rune limitation: X11 activation of a window that the
        // same open creates is ignored (the request reaches it before it is mapped), so a
        // windowless Launcher would show without focus the first time on X11.
        let launcher = App::new(AppSpec::new(
            "View Everything Launcher",
            LAUNCHER_SIZE,
            Launcher::default,
            launcher_view,
        ))
        .keep_running();
        let (home_handle, launcher_handle) = (home.handle(), launcher.handle());
        let (home_for_launcher, launcher_for_home) = (home_handle.clone(), launcher_handle.clone());
        let home = home.init(move || Home {
            status: format!("Asking the desktop for {trigger}"),
            trigger,
            opens: 0,
            me: Some(home_handle),
            launcher: Some(launcher_for_home),
        });
        let launcher = launcher
            .init(move || Launcher {
                query: TextEdit::new(""),
                had_focus: false,
                me: Some(launcher_handle),
                home: Some(home_for_launcher),
            })
            .on_focus(|s, focused, tx| {
                eprintln!("launcher: focused {focused}");
                if focused {
                    s.had_focus = true;
                } else if s.had_focus {
                    close(s, "losing focus", tx);
                }
            });
        // Rune has no keep-above for a Wayland toplevel (no protocol for it): there the
        // Launcher is on top because the compositor raises the window it activates.
        let options = WindowOptions::default()
            .visible(false)
            .borderless(true)
            .always_on_top(true)
            .resizable(false)
            .min_size((0.0, 0.0));
        let windows: Vec<rune::AnyWindowSpec> = vec![
            WindowSpec::from_app("home", home).into(),
            WindowSpec::from_app("launcher", launcher).options(options).into(),
        ];
        windows
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime, Shell};

    fn launcher() -> Runtime<Launcher> {
        let mut state = Launcher::default();
        state.query.focused = true;
        let mut rt = Runtime::new(state, launcher_view, LAUNCHER_SIZE, Env::default());
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<Launcher>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.1);
    }

    #[test]
    fn esc_closes_the_launcher() {
        let mut rt = launcher();
        press(&mut rt, Key::Text("rep".into()));
        assert_eq!(rt.take_shell_request(), None);
        press(&mut rt, Key::Escape);
        assert_eq!(rt.take_shell_request(), Some(Shell::Close));
    }

    #[test]
    fn typing_goes_to_the_query() {
        let mut rt = launcher();
        press(&mut rt, Key::Text("report".into()));
        assert_eq!(rt.state.query.text, "report");
    }

    #[test]
    fn the_settings_default_is_asked_for_as_rune_spells_it() {
        assert_eq!(Keys::parse(hotkey::DEFAULT).unwrap().to_string().to_ascii_lowercase(), "alt+space");
        assert!("alt+space".parse::<rune::Shortcut>().is_ok());
    }
}
