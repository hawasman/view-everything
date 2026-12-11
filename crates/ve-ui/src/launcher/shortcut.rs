//! The Launcher's global shortcut (Settings' `launcher_shortcut`, `Alt+Space` by default), bound
//! by Rune as spike #85 proved: the GlobalShortcuts portal on Wayland (and for an X11 window in a
//! Wayland session), a passive key grab on X11, `RegisterHotKey` on Windows, Carbon on macOS.
//! [`bind`] binds it at startup and again whenever Settings changes it, and reports what the
//! desktop made of it ([`Status`]) for Settings to show.
//!
//! What the desktops do with a change (#104):
//! - KDE Plasma 6 (seen in the UI sandbox): the first binding shows its "Global Shortcuts
//!   Requested" dialog, with a warning when the keys are taken (Alt+Space is KRunner's), and
//!   OK binds them anyway. Later BindShortcuts calls for the same id show no dialog and keep the
//!   stored keys, so a change opens System Settings → Shortcuts on View Everything
//!   (ConfigureShortcuts) to set it there; the new keys then work at once.
//! - GNOME: not seen (no GNOME session to run in). The code treats it as KDE: a change opens
//!   its shortcut settings where its portal offers ConfigureShortcuts (version 2), and Settings
//!   says to change it in GNOME's keyboard settings where not; unverified on a GNOME desktop.
//! - X11, Windows and macOS grab the keys directly: a change applies at once, or is refused
//!   when another program holds them.

use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use rune::{AppHandle, Shortcut, ShortcutError, ShortcutId};
use ve_ui_model::hotkey::Keys;

use super::Launcher;

/// The id the desktop keeps the binding under, as ve-app's portal binding names it.
const ID: &str = "launcher";

/// What came of asking the desktop for the shortcut, as rc.1's Settings shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waiting for the desktop's answer (on Wayland, the user's answer in its dialog).
    Pending,
    /// Pressing it opens the Launcher. Rune limitation: Rune does not say which trigger the
    /// portal's dialog settled on, so this is the shortcut asked for.
    Active(String),
    /// A change on a Wayland desktop: the portal keeps the binding it stored for the Launcher
    /// and takes a new preferred trigger only for a shortcut it has not seen (KDE asks no
    /// dialog and keeps the old keys), so the change is made in the desktop's shortcut settings.
    /// `settings_opened`: they were opened for it (ConfigureShortcuts, portal version 2).
    InDesktop { asked: String, settings_opened: bool },
    /// The desktop would not give it.
    Refused(Refusal),
}

/// Why the desktop gave no shortcut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Another binding holds the keys. `settings_opened`: the desktop's shortcut settings were
    /// opened to change it (Wayland, where the portal offers ConfigureShortcuts).
    Held { trigger: String, settings_opened: bool },
    /// Declined in the desktop's dialog.
    Declined,
    /// Any other reason, as the desktop or Rune gave it.
    Other(String),
}

/// The registration held now, released before the next one. Binds run one at a time.
static BOUND: Mutex<Option<ShortcutId>> = Mutex::new(None);

/// `text` (as Settings writes it, `Alt+Space`) the way Rune parses accelerators (`alt+space`).
pub fn trigger(text: &str) -> Result<String, String> {
    Keys::parse(text).map(|keys| keys.to_string().to_ascii_lowercase())
}

/// Asks the desktop for `text` off the UI thread, releasing the shortcut bound before, and
/// hands what came of it to `report` (first [`Status::Pending`], then the answer). On Wayland the
/// portal may show a consent dialog, and Rune's startup registration (`App::global_shortcut_named`)
/// waits for its answer before showing any window, hence the thread. `changed`: Settings
/// changed it (not a startup), so where the desktop keeps the binding itself, or another binding
/// holds the keys, its shortcut settings open to make the change there.
pub fn bind(text: &str, launcher: AppHandle<Launcher>, changed: bool, report: impl Fn(Status) + Send + 'static) {
    let refused = |reason: String| Status::Refused(Refusal::Other(reason));
    let trigger = match trigger(text) {
        Ok(trigger) => trigger,
        Err(e) => return report(refused(e)),
    };
    let shortcut: Shortcut = match trigger.parse() {
        Ok(shortcut) => shortcut,
        Err(e) => return report(refused(format!("Rune cannot read {trigger}: {e}"))),
    };
    let asked = Keys::parse(text).map(|k| k.to_string()).unwrap_or_else(|_| text.to_owned());
    report(Status::Pending);
    let spawned = thread::Builder::new().name("launcher-shortcut".into()).spawn(move || {
        let mut bound = BOUND.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = bound.take() {
            // Unknown when the desktop already dropped it: nothing is left to release.
            let _ = launcher.unregister_shortcut(old);
        }
        let started = Instant::now();
        let result = loop {
            match launcher.register_shortcut_named(shortcut.clone(), ID, "Open the View Everything Launcher", super::toggle_here) {
                // The Launcher's host starts with the event loop; wait for it.
                Err(ShortcutError::NotRunning) if started.elapsed() < Duration::from_secs(5) => thread::sleep(Duration::from_millis(50)),
                result => break result,
            }
        };
        let status = match result {
            Ok(id) => {
                *bound = Some(id);
                eprintln!("Launcher shortcut: {trigger} ({} ms)", started.elapsed().as_millis());
                if changed && portal() {
                    Status::InDesktop {
                        settings_opened: open_desktop_settings(),
                        asked,
                    }
                } else {
                    Status::Active(asked)
                }
            }
            Err(e) => {
                eprintln!("No Launcher shortcut: the desktop gave none for {trigger}: {e}");
                Status::Refused(match e {
                    ShortcutError::Conflict => Refusal::Held {
                        settings_opened: changed && open_desktop_settings(),
                        trigger: asked,
                    },
                    ShortcutError::PermissionDenied => Refusal::Declined,
                    e => Refusal::Other(e.to_string()),
                })
            }
        };
        drop(bound);
        report(status);
    });
    if let Err(e) = spawned {
        eprintln!("No Launcher shortcut: {e}");
    }
}

/// Opens the desktop's settings for this app's global shortcuts, where the GlobalShortcuts
/// portal offers ConfigureShortcuts (version 2). Rune limitation: Rune has no ConfigureShortcuts
/// and keeps its portal session to itself, so this asks the portal from a session of our own,
/// which the desktop ties to the same app id. Whether the settings opened.
#[cfg(target_os = "linux")]
fn open_desktop_settings() -> bool {
    use ashpd::desktop::global_shortcuts::GlobalShortcuts;

    if !portal() {
        return false;
    }
    let opened = block_on(async {
        let connection = ashpd::zbus::Connection::session().await?;
        if let Ok(app_id) = ashpd::AppID::try_from(ve_ui_model::APP_ID) {
            // An older portal finds the app by its desktop file instead.
            let _ = ashpd::register_host_app_with_connection(connection.clone(), app_id).await;
        }
        let portal = GlobalShortcuts::with_connection(connection).await?;
        if portal.version() < 2 {
            return Ok(false);
        }
        let session = portal.create_session(Default::default()).await?;
        portal.configure_shortcuts(&session, None, Default::default()).await?;
        Ok::<_, ashpd::Error>(true)
    });
    opened.unwrap_or_else(|e| {
        eprintln!("The desktop's shortcut settings did not open: {e}");
        false
    })
}

#[cfg(not(target_os = "linux"))]
fn open_desktop_settings() -> bool {
    false
}

/// Whether Rune binds through the GlobalShortcuts portal: in a Wayland session, for a Wayland
/// or an X11 window alike, by Rune's rule (`XDG_SESSION_TYPE`, else `WAYLAND_DISPLAY`).
fn portal() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let var = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    match var("XDG_SESSION_TYPE") {
        Some(t) if t.trim().eq_ignore_ascii_case("wayland") => true,
        Some(t) if t.trim().eq_ignore_ascii_case("x11") => false,
        _ => var("WAYLAND_DISPLAY").is_some(),
    }
}

/// Runs `future` on this thread: the one portal call [`open_desktop_settings`] makes needs no
/// runtime of its own.
#[cfg(target_os = "linux")]
fn block_on<F: Future>(future: F) -> F::Output {
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => thread::park(),
        }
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
