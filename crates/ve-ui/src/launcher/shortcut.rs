//! The Launcher's global shortcut (Settings' `launcher_shortcut`, `Alt+Space` by default), bound
//! by Rune as spike #85 proved: the GlobalShortcuts portal on Wayland (and for an X11 window in a
//! Wayland session), a passive key grab on X11, `RegisterHotKey` on Windows, Carbon on macOS.

use std::thread;
use std::time::{Duration, Instant};

use rune::{AppHandle, Shortcut, ShortcutError};
use ve_ui_model::hotkey::Keys;

use super::Launcher;

/// The id the desktop keeps the binding under, as ve-app's portal binding names it.
const ID: &str = "launcher";

/// `text` (as Settings writes it, `Alt+Space`) the way Rune parses accelerators (`alt+space`).
pub fn trigger(text: &str) -> Result<String, String> {
    Keys::parse(text).map(|keys| keys.to_string().to_ascii_lowercase())
}

/// Asks the desktop for `text` once the window runs, off the UI thread: on Wayland the portal may
/// show a consent dialog, and Rune's startup registration (`App::global_shortcut_named`) waits for
/// its answer before showing any window. What came of it goes to stderr (`app.log`).
pub fn bind(text: &str, launcher: AppHandle<Launcher>) {
    let trigger = match trigger(text) {
        Ok(trigger) => trigger,
        Err(e) => return eprintln!("No Launcher shortcut: {e}"),
    };
    let spawned = thread::Builder::new().name("launcher-shortcut".into()).spawn(move || {
        let shortcut: Shortcut = match trigger.parse() {
            Ok(shortcut) => shortcut,
            Err(e) => return eprintln!("No Launcher shortcut: Rune cannot read {trigger}: {e}"),
        };
        let started = Instant::now();
        let result = loop {
            match launcher.register_shortcut_named(shortcut.clone(), ID, "Open the View Everything Launcher", super::toggle_here) {
                // The Launcher's host starts with the event loop; wait for it.
                Err(ShortcutError::NotRunning) if started.elapsed() < Duration::from_secs(5) => thread::sleep(Duration::from_millis(50)),
                result => break result,
            }
        };
        match result {
            Ok(_) => eprintln!("Launcher shortcut: {trigger} ({} ms)", started.elapsed().as_millis()),
            Err(e) => eprintln!("No Launcher shortcut: the desktop gave none for {trigger}: {e}"),
        }
    });
    if let Err(e) = spawned {
        eprintln!("No Launcher shortcut: {e}");
    }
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
pub fn x11_token() -> Option<String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) {
        return None;
    }
    x11_time().map(|time| format!("view-everything-launcher_TIME{time}"))
}

#[cfg(not(target_os = "linux"))]
pub fn x11_token() -> Option<String> {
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
    // Runs on the UI thread: a server that never answers costs at most this long.
    let deadline = Instant::now() + Duration::from_millis(100);
    let time = loop {
        match conn.poll_for_event().ok()? {
            Some(Event::PropertyNotify(e)) => break Some(e.time),
            Some(_) => {}
            None if Instant::now() >= deadline => break None,
            None => thread::sleep(Duration::from_millis(1)),
        }
    };
    let _ = conn.destroy_window(window);
    let _ = conn.flush();
    time
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_shortcuts_are_asked_for_as_rune_spells_them() {
        assert_eq!(trigger(ve_ui_model::hotkey::DEFAULT).unwrap(), "alt+space");
        assert!("alt+space".parse::<Shortcut>().is_ok());
        assert!(trigger("Ctrl+Alt+K").unwrap().parse::<Shortcut>().is_ok());
        assert!(trigger("").is_err());
    }
}
