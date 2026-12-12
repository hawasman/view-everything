//! The Launcher's global shortcut (Settings' `launcher_shortcut`, `Ctrl+Alt+Space` by default),
//! bound by Rune as spike #85 proved: the GlobalShortcuts portal on Wayland (and for an X11 window
//! in a Wayland session), a passive key grab on X11, `RegisterHotKey` on Windows, Carbon on macOS.
//! [`bind`] binds it at startup and again whenever Settings changes it, and reports what the
//! desktop made of it ([`Status`]) for Settings to show; [`recheck`] asks again once the user
//! may have changed it in the desktop's settings.
//!
//! What the desktops do (#104, #154):
//! - KDE Plasma 6 (seen in the UI sandbox): the first binding shows its "Global Shortcuts
//!   Requested" dialog, with a warning when the keys are taken, and OK stores them anyway; a
//!   taken key then keeps working for its first owner (Alt+Space stays KRunner's), so the
//!   portal's success says nothing. Later BindShortcuts calls for the same id show no dialog
//!   and keep the stored keys (so a shortcut captured in Settings never reached KDE: #160), so
//!   a change is given to our binding in KDE's shortcut daemon (kglobalaccel,
//!   `setForeignShortcutKeys`), as System Settings → Shortcuts would; the new keys then work at
//!   once, from any app. Only if that fails does System Settings open on View Everything
//!   (ConfigureShortcuts) to set it there. Which app a key opens is read back from the daemon,
//!   so Settings only says the shortcut works once KDE gives it to us.
//! - GNOME: not seen (no GNOME session to run in). The code treats it as KDE: a change opens
//!   its shortcut settings where its portal offers ConfigureShortcuts (version 2). With no
//!   daemon to read back, Settings says the shortcut was asked for, not that it works.
//! - X11, Windows and macOS grab the keys directly: a change applies at once, or is refused
//!   when another program holds them.

use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use rune::{AppHandle, Shortcut, ShortcutError, ShortcutId};
use ve_ui_model::hotkey::Keys;

use super::Launcher;

/// The id the desktop keeps the binding under, as the window before 0.3 named it, so a binding made then still holds.
const ID: &str = "launcher";
/// What the desktop calls the binding.
const DESCRIPTION: &str = "Open the View Everything Launcher";

/// What came of asking the desktop for the shortcut, as rc.1's Settings shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waiting for the desktop's answer (on Wayland, the user's answer in its dialog).
    Pending,
    /// Pressing it opens the Launcher: the key grab took it, or KDE's daemon says the keys are
    /// ours.
    Active(String),
    /// The portal took it, but the desktop does not say which keys it gave. Rune limitation:
    /// Rune keeps the trigger in the portal's answer to itself.
    Unconfirmed(String),
    /// The desktop keeps another key (or none) for the Launcher: on a change, the portal keeps
    /// the binding it stored and takes a new preferred trigger only for a shortcut it has not
    /// seen. `settings_opened`: its shortcut settings were opened to set `asked` there
    /// (ConfigureShortcuts, portal version 2).
    InDesktop { asked: String, settings_opened: bool },
    /// The desktop would not give it.
    Refused(Refusal),
}

/// Why the desktop gave no shortcut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Another binding holds the keys; `by` names its owner where the desktop says (KRunner).
    /// `settings_opened`: the desktop's shortcut settings were opened to change it.
    Held {
        trigger: String,
        by: Option<String>,
        settings_opened: bool,
    },
    /// Declined in the desktop's dialog.
    Declined,
    /// Any other reason, as the desktop or Rune gave it.
    Other(String),
}

/// The registration held now, released before the next one. Binds run one at a time.
static BOUND: Mutex<Option<ShortcutId>> = Mutex::new(None);

/// The keys last asked for and what the desktop made of them, for the Launcher's hint.
static LAST: Mutex<Option<(String, Status)>> = Mutex::new(None);

fn remember(asked: &str, status: &Status) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((asked.to_owned(), status.clone()));
}

/// What the Launcher's hint says while its shortcut does not (yet) work: `None` once it does,
/// or before it was asked for (a headless run). Until the desktop confirms the binding the
/// hint never says the keys work (#164).
pub fn hint() -> Option<String> {
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (asked, status) = last.as_ref()?;
    hint_for(asked, status)
}

fn hint_for(asked: &str, status: &Status) -> Option<String> {
    match status {
        Status::Active(_) => None,
        Status::Pending => Some(format!("Waiting for your desktop to approve {asked}: answer its shortcut dialog")),
        _ => Some(format!("{asked} may not open the Launcher: Settings → Launcher says why")),
    }
}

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
    let asked = Keys::parse(text).map(|k| k.to_string()).unwrap_or_else(|_| text.to_owned());
    let remembered = asked.clone();
    let report = move |status: Status| {
        remember(&remembered, &status);
        report(status);
    };
    let refused = |reason: String| Status::Refused(Refusal::Other(reason));
    let trigger = match trigger(text) {
        Ok(trigger) => trigger,
        Err(e) => return report(refused(e)),
    };
    let shortcut: Shortcut = match trigger.parse() {
        Ok(shortcut) => shortcut,
        Err(e) => return report(refused(format!("Rune cannot read {trigger}: {e}"))),
    };
    report(Status::Pending);
    let spawned = thread::Builder::new().name("launcher-shortcut".into()).spawn(move || {
        let mut bound = BOUND.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = bound.take() {
            // Unknown when the desktop already dropped it: nothing is left to release.
            let _ = launcher.unregister_shortcut(old);
        }
        let started = Instant::now();
        let result = loop {
            match launcher.register_shortcut_named(shortcut.clone(), ID, DESCRIPTION, super::toggle_here) {
                // The Launcher's host starts with the event loop; wait for it.
                Err(ShortcutError::NotRunning) if started.elapsed() < Duration::from_secs(5) => thread::sleep(Duration::from_millis(50)),
                result => break result,
            }
        };
        let status = match result {
            Ok(id) => {
                *bound = Some(id);
                if portal() {
                    on_portal(&asked, changed)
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
                        by: None,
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

/// What a binding the portal accepted gives, as KDE's daemon tells it. Where nobody holds the
/// asked keys (KDE kept the binding's earlier keys), they are given to the binding directly;
/// only when that fails does `changed` open the desktop's shortcut settings to set them there.
fn on_portal(asked: &str, changed: bool) -> Status {
    let open = || changed && open_desktop_settings();
    match holder(asked) {
        Some(Holder::Nobody) if assign(asked) && holder(asked) == Some(Holder::Us) => {
            eprintln!("Launcher shortcut: {asked} given to the Launcher in KDE's shortcuts");
            Status::Active(asked.to_owned())
        }
        Some(Holder::Us) => Status::Active(asked.to_owned()),
        Some(Holder::Other(by)) => {
            eprintln!("Launcher shortcut: {asked} stays {by}'s");
            Status::Refused(Refusal::Held {
                trigger: asked.to_owned(),
                by: Some(by),
                settings_opened: open(),
            })
        }
        Some(Holder::Nobody) => Status::InDesktop {
            asked: asked.to_owned(),
            settings_opened: open(),
        },
        None if changed => Status::InDesktop {
            asked: asked.to_owned(),
            settings_opened: open_desktop_settings(),
        },
        None => Status::Unconfirmed(asked.to_owned()),
    }
}

/// Asks again, off the UI thread, what `text` opens now (the user may have set it in the
/// desktop's settings since), and hands it to `report`. Only where the answer can change and
/// be told: a portal desktop whose daemon says who holds a key (KDE).
pub fn recheck(text: &str, report: impl FnOnce(Status) + Send + 'static) {
    if !portal() {
        return;
    }
    let Ok(asked) = Keys::parse(text).map(|k| k.to_string()) else {
        return;
    };
    let spawned = thread::Builder::new().name("launcher-shortcut".into()).spawn(move || {
        if holder(&asked).is_some() {
            let status = on_portal(&asked, false);
            remember(&asked, &status);
            report(status);
        }
    });
    if let Err(e) = spawned {
        eprintln!("Launcher shortcut not checked: {e}");
    }
}

/// Who the desktop gives a key to.
#[derive(Debug, PartialEq, Eq)]
enum Holder {
    Us,
    /// Another app, by the name the desktop shows.
    Other(String),
    Nobody,
}

/// Who KDE's shortcut daemon gives `keys` (as Settings writes them) to; `None` without the
/// daemon (not KDE) or when it does not answer.
#[cfg(target_os = "linux")]
fn holder(keys: &str) -> Option<Holder> {
    /// KDE's KGlobalShortcutInfo: action id and name, component id and name, context id and
    /// name, keys, default keys.
    type Info = (String, String, String, String, String, String, Vec<i32>, Vec<i32>);
    let key = qt_key(keys)?;
    let infos = block_on(async {
        let connection = ashpd::zbus::Connection::session().await?;
        let reply = connection
            .call_method(
                Some("org.kde.kglobalaccel"),
                "/kglobalaccel",
                Some("org.kde.KGlobalAccel"),
                "getGlobalShortcutsByKey",
                &(key,),
            )
            .await?;
        reply.body().deserialize::<Vec<Info>>()
    })
    .ok()?;
    Some(holder_of(infos.iter().map(|i| (i.0.as_str(), i.2.as_str(), i.3.as_str()))))
}

#[cfg(not(target_os = "linux"))]
fn holder(_: &str) -> Option<Holder> {
    None
}

/// The holder among the daemon's `(action, component, component name)` entries for a key: the
/// first, which KDE gives the key to when several share it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn holder_of<'a>(mut infos: impl Iterator<Item = (&'a str, &'a str, &'a str)>) -> Holder {
    match infos.next() {
        None => Holder::Nobody,
        Some((action, component, _)) if action == ID && component == ve_ui_model::APP_ID => Holder::Us,
        Some((_, component, name)) => Holder::Other(if name.is_empty() { component } else { name }.to_owned()),
    }
}

/// `keys` as Settings writes them (`Ctrl+Alt+Space`) as Qt's key code, which KDE's daemon is
/// asked with.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn qt_key(keys: &str) -> Option<i32> {
    let mut code = 0i32;
    for part in keys.split('+') {
        code |= match part {
            "Shift" => 0x0200_0000,
            "Ctrl" => 0x0400_0000,
            "Alt" => 0x0800_0000,
            "Super" => 0x1000_0000,
            "Space" => 0x20,
            "Enter" => 0x0100_0004,
            "Tab" => 0x0100_0001,
            key if key.len() == 1 && key.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) => i32::from(key.as_bytes()[0]),
            key => 0x0100_002f + key.strip_prefix('F')?.parse::<i32>().ok().filter(|n| (1..=35).contains(n))?,
        };
    }
    Some(code)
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

/// Gives our portal binding `keys` (as Settings writes them) in KDE's shortcut daemon, as its
/// System Settings page would: KDE's portal keeps the keys it stored for a binding it has seen
/// and ignores the new preferred trigger (#160), so a changed shortcut reaches KDE only this way.
/// The keys work at once, from any app. Whether the daemon took them; `false` without the
/// daemon (not KDE).
#[cfg(target_os = "linux")]
fn assign(keys: &str) -> bool {
    let Some(key) = qt_key(keys) else { return false };
    let action = [ve_ui_model::APP_ID, ID, ve_ui_model::APP_NAME, DESCRIPTION];
    // A QKeySequence on the bus: up to four key codes, the unused ones 0.
    let sequences = vec![(vec![key, 0, 0, 0],)];
    let done = block_on(async {
        let connection = ashpd::zbus::Connection::session().await?;
        connection
            .call_method(
                Some("org.kde.kglobalaccel"),
                "/kglobalaccel",
                Some("org.kde.KGlobalAccel"),
                "setForeignShortcutKeys",
                &(action.as_slice(), sequences),
            )
            .await
    });
    done.map_err(|e| eprintln!("KDE did not take {keys} for the Launcher: {e}")).is_ok()
}

#[cfg(not(target_os = "linux"))]
fn assign(_: &str) -> bool {
    false
}

/// Runs `future` on this thread: the one portal or daemon call it makes needs no runtime of
/// its own.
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
        let default = trigger(ve_ui_model::hotkey::DEFAULT).unwrap();
        assert!(default.parse::<Shortcut>().is_ok(), "{default}");
        assert!(trigger("Ctrl+Alt+K").unwrap().parse::<Shortcut>().is_ok());
        assert!(trigger("").is_err());
    }

    #[test]
    fn kde_is_asked_with_qt_key_codes() {
        // As kglobalaccel answered in the sandbox: Alt+Space 134217760, Ctrl+Alt+Space 201326624.
        assert_eq!(qt_key("Alt+Space"), Some(134_217_760));
        assert_eq!(qt_key("Ctrl+Alt+Space"), Some(201_326_624));
        assert_eq!(qt_key("Ctrl+Shift+K"), Some(0x0600_004b));
        assert_eq!(qt_key("Super+1"), Some(0x1000_0031));
        assert_eq!(qt_key("F12"), Some(0x0100_003b));
        assert_eq!(qt_key("Alt+Enter"), Some(0x0900_0004));
        assert_eq!(qt_key("Alt+F99"), None);
    }

    #[test]
    fn the_launcher_hint_never_says_an_unconfirmed_shortcut_works() {
        let keys = "Ctrl+Alt+Space";
        assert_eq!(hint_for(keys, &Status::Active(keys.into())), None);
        assert_eq!(
            hint_for(keys, &Status::Pending).as_deref(),
            Some("Waiting for your desktop to approve Ctrl+Alt+Space: answer its shortcut dialog")
        );
        for status in [
            Status::Unconfirmed(keys.into()),
            Status::Refused(Refusal::Declined),
            Status::InDesktop {
                asked: keys.into(),
                settings_opened: false,
            },
        ] {
            assert!(hint_for(keys, &status).is_some_and(|h| h.contains("may not open")), "{status:?}");
        }
    }

    #[test]
    fn only_a_key_kde_gives_the_launcher_counts_as_ours() {
        let app = ve_ui_model::APP_ID;
        assert_eq!(holder_of([].into_iter()), Holder::Nobody);
        assert_eq!(holder_of([("launcher", app, "View Everything")].into_iter()), Holder::Us);
        // Both stored on Alt+Space: KRunner, registered first, keeps it.
        let shared = [
            ("_launch", "org.kde.krunner.desktop", "KRunner"),
            ("launcher", app, "View Everything"),
        ];
        assert_eq!(holder_of(shared.into_iter()), Holder::Other("KRunner".into()));
        assert_eq!(holder_of([("x", "some.app", "")].into_iter()), Holder::Other("some.app".into()));
    }
}
