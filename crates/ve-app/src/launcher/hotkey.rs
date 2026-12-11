//! The Launcher's global shortcut. On a Wayland desktop it is asked of the GlobalShortcuts portal
//! (the desktop may bind another key, or none); elsewhere (X11, Windows, macOS) the key is grabbed
//! directly, which fails when another program holds it. Either way [`Shortcut`] says what came of
//! it, for Settings to show, and calls `on_press` when the key is pressed.

use global_hotkey::hotkey::HotKey;
use gpui_kit::*;
use std::rc::Rc;
use ve_ui_model::hotkey::Keys;

/// What came of asking for the shortcut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waiting for the desktop's answer.
    Pending,
    /// Pressing `trigger` opens the Launcher. `trigger` is what the desktop reports; on Wayland
    /// it may differ from what was asked for (`as_asked` is false then).
    Active { trigger: String, as_asked: bool },
    /// The desktop would not give it, with its reason.
    Refused(String),
}

/// Where the key comes from.
enum Backend {
    None,
    /// Grabbed directly (X11, Windows, macOS).
    Grab {
        manager: global_hotkey::GlobalHotKeyManager,
        key: HotKey,
    },
    /// Bound through the GlobalShortcuts portal: dropping the task stops listening, and the
    /// session, kept as soon as it exists, is closed on release so the desktop forgets the binding.
    #[cfg(target_os = "linux")]
    Portal {
        _listening: Task<()>,
        session: portal::Kept,
    },
}

/// The Launcher's global shortcut, re-bound when Settings changes it.
pub struct Shortcut {
    status: Status,
    backend: Backend,
    on_press: Rc<dyn Fn(&mut App)>,
}

impl Shortcut {
    /// Asks for the shortcut `text` names and calls `on_press` each time it is pressed.
    pub fn start(text: &str, on_press: impl Fn(&mut App) + 'static, cx: &mut App) -> Entity<Shortcut> {
        let shortcut = cx.new(|_| Shortcut {
            status: Status::Pending,
            backend: Backend::None,
            on_press: Rc::new(on_press),
        });
        let text = text.to_owned();
        shortcut.update(cx, |s, cx| {
            if let Err(e) = s.set(&text, cx) {
                s.status = Status::Refused(e);
            }
        });
        shortcut
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Replaces the shortcut with the one `text` names, returning it as Settings writes it.
    /// `Err` (nothing changes) when the text names no usable shortcut.
    pub fn set(&mut self, text: &str, cx: &mut Context<Self>) -> Result<String, String> {
        let keys = Keys::parse(text)?;
        self.release(cx);
        self.status = Status::Pending;
        if wayland() {
            #[cfg(target_os = "linux")]
            self.bind_portal(keys, cx);
        } else {
            self.grab(keys, cx);
        }
        cx.notify();
        Ok(keys.to_string())
    }

    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    fn release(&mut self, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.backend, Backend::None) {
            Backend::Grab { manager, key } => {
                let _ = manager.unregister(key);
            }
            #[cfg(target_os = "linux")]
            Backend::Portal { session, .. } => {
                if let Some(session) = session.borrow_mut().take() {
                    cx.spawn(async move |_, _| {
                        let _ = session.close().await;
                    })
                    .detach();
                }
            }
            Backend::None => {}
        }
    }

    fn grab(&mut self, keys: Keys, cx: &mut Context<Self>) {
        #[cfg(all(unix, not(target_os = "macos")))]
        if std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
            self.status = Status::Refused("No X11 display to register a global shortcut with".into());
            return;
        }
        let manager = match global_hotkey::GlobalHotKeyManager::new() {
            Ok(manager) => manager,
            Err(e) => {
                self.status = Status::Refused(e.to_string());
                return;
            }
        };
        let key = keys.hot_key();
        if let Err(e) = manager.register(key) {
            self.status = Status::Refused(match e {
                global_hotkey::Error::AlreadyRegistered(_) => format!("{keys} is already taken by another program"),
                e => e.to_string(),
            });
            return;
        }
        self.status = Status::Active {
            trigger: keys.to_string(),
            as_asked: true,
        };
        self.backend = Backend::Grab { manager, key };
        listen_for_grabs(cx);
    }

    #[cfg(target_os = "linux")]
    fn bind_portal(&mut self, keys: Keys, cx: &mut Context<Self>) {
        let session = portal::Kept::default();
        let kept = session.clone();
        let listening = cx.spawn(async move |this, cx| {
            let (presses, status) = match portal::bind(&keys.portal_trigger(), &kept).await {
                Ok((presses, trigger)) => {
                    // The desktop may spell the trigger its own way; read back, it may still be the one asked for.
                    let as_asked = Keys::parse(&trigger) == Ok(keys);
                    (Some(presses), Status::Active { trigger, as_asked })
                }
                Err(reason) => (None, Status::Refused(reason)),
            };
            let still_here = this.update(cx, |s, cx| {
                s.status = status;
                cx.notify();
            });
            let (Some(mut presses), Ok(())) = (presses, still_here) else {
                return;
            };
            while presses.next().await.is_some() {
                let Ok(on_press) = this.read_with(cx, |s, _| s.on_press.clone()) else {
                    return;
                };
                cx.update(|cx| on_press(cx));
            }
        });
        self.backend = Backend::Portal {
            _listening: listening,
            session,
        };
    }
}

/// Whether the desktop is a Wayland session, where only the portal can give a global shortcut.
/// That holds for an X11 (Xwayland) window too: the compositor sees every key first, so an X11
/// grab "succeeds" yet never sees a key the compositor binds itself (KDE's Alt+Space).
fn wayland() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    cfg!(target_os = "linux") && (set("WAYLAND_DISPLAY") || std::env::var_os("XDG_SESSION_TYPE").is_some_and(|t| t == "wayland"))
}

/// Forwards presses of grabbed keys to the app's thread. The handler is process-wide and set
/// once; the one Shortcut entity alive receives them.
fn listen_for_grabs(cx: &mut Context<Shortcut>) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let mut first = false;
    STARTED.call_once(|| first = true);
    if !first {
        return;
    }
    let (tx, rx) = async_channel::unbounded::<()>();
    global_hotkey::GlobalHotKeyEvent::set_event_handler(Some(move |event: global_hotkey::GlobalHotKeyEvent| {
        if event.state() == global_hotkey::HotKeyState::Pressed {
            let _ = tx.try_send(());
        }
    }));
    cx.spawn(async move |this, cx| {
        while rx.recv().await.is_ok() {
            let Ok(on_press) = this.read_with(cx, |s, _| s.on_press.clone()) else {
                return;
            };
            cx.update(|cx| on_press(cx));
        }
    })
    .detach();
}

#[cfg(target_os = "linux")]
mod portal {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use futures_lite::Stream;
    pub use futures_lite::StreamExt;
    use std::cell::RefCell;
    use std::pin::Pin;
    use std::rc::Rc;

    use ve_ui_model::APP_ID;

    const ID: &str = "launcher";

    pub type Session = ashpd::desktop::Session<GlobalShortcuts>;

    /// Where a session is kept from the moment it exists, so a binding given up while the
    /// desktop still asks (a dialog open) is closed too.
    pub type Kept = Rc<RefCell<Option<Rc<Session>>>>;

    /// The presses of a bound shortcut.
    pub type Presses = Pin<Box<dyn Stream<Item = ()>>>;

    /// Binds the Launcher's shortcut, preferring `trigger`, keeping its session in `kept`.
    /// Returns its presses and the trigger the desktop chose, or why none was bound.
    pub async fn bind(trigger: &str, kept: &Kept) -> Result<(Presses, String), String> {
        // A connection of its own: the portal ties an app id to a connection once, and GPUI's
        // connection may have talked to the portal already.
        let connection = ashpd::zbus::Connection::session()
            .await
            .map_err(|e| format!("The desktop offers no global shortcuts ({e})"))?;
        let app_id = ashpd::AppID::try_from(APP_ID).expect("APP_ID is a valid app id");
        // An older portal without the host registry finds the app another way, so a failure
        // here is only told if the shortcut is then refused: the portal registers the id only
        // when it finds the app's desktop file (`<APP_ID>.desktop`, installed by the packages).
        let unregistered = ashpd::register_host_app_with_connection(connection.clone(), app_id)
            .await
            .err()
            .map(|e| format!("; it did not register the app ({e}), which needs {APP_ID}.desktop installed"))
            .unwrap_or_default();
        let refused = |e: ashpd::Error| format!("The desktop refused a global shortcut ({e}){unregistered}");
        let portal = GlobalShortcuts::with_connection(connection)
            .await
            .map_err(|e| format!("The desktop offers no global shortcuts ({e})"))?;
        let session = Rc::new(portal.create_session(Default::default()).await.map_err(refused)?);
        *kept.borrow_mut() = Some(session.clone());
        let shortcut = NewShortcut::new(ID, "Open the View Everything Launcher").preferred_trigger(Some(trigger));
        let bound = portal
            .bind_shortcuts(&session, &[shortcut], None, Default::default())
            .await
            .and_then(|request| request.response())
            .map_err(|e| match e {
                ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => "Declined in the desktop's dialog".to_owned(),
                e => refused(e),
            })?;
        let trigger = bound
            .shortcuts()
            .iter()
            .find(|s| s.id() == ID)
            .map(|s| s.trigger_description().to_owned())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| "The desktop bound no key to it; set one in its shortcut settings".to_owned())?;
        let presses = portal
            .receive_activated()
            .await
            .map_err(refused)?
            .filter(|a| a.shortcut_id() == ID)
            .map(|_| ());
        Ok((Box::pin(presses), trigger))
    }
}

#[cfg(target_os = "linux")]
use portal::StreamExt as _;
