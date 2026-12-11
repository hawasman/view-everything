//! The app-level owner of the Engine (ADR-0012). The window is one view of it, the tray and the
//! Launcher are others: the window can close while indexing, Live updates and Tasks go on, and a
//! window opened later binds to the same Engine. The Engine itself knows nothing of GPUI.

use crate::launcher::{self, Shortcut};
use crate::settings::Settings;
use crate::tray::{Tray, TrayAction, TrayState};
use async_channel::{Receiver, Sender};
use gpui_kit::*;
use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use ve_core::CategoryMap;
use ve_engine::permissions::{Hooks, Kind};
use ve_engine::ui;
use ve_engine::{Config, Engine, Repaint};
use ve_scan::VolumeInfo;

/// How often the tray menu catches up with the running Tasks.
const TRAY_REFRESH: Duration = Duration::from_secs(1);

/// How long a `ve ui` command waits for the window to run it.
const UI_TIMEOUT: Duration = Duration::from_secs(10);

/// A `ve ui` command on its way to the window, and where its answer goes.
type UiRequest = (ui::Command, std::sync::mpsc::SyncSender<Result<ui::Status, String>>);

/// The window's side of two wake-up lines. Attaching a new window replaces the sender, which
/// ends the previous window's loops.
#[derive(Default)]
struct Wires {
    /// "Something the window shows changed" (the Engine's repaint closure).
    wake: Option<Sender<()>>,
    /// Volumes mounted or unmounted while a window is open.
    mounts: Option<Sender<Vec<VolumeInfo>>>,
}

pub struct Host {
    pub engine: Arc<Engine>,
    pub categories: CategoryMap,
    /// The Volumes mounted now.
    pub volumes: Vec<VolumeInfo>,
    pub repaint: Repaint,
    wires: Arc<Mutex<Wires>>,
    tray: Option<Tray>,
    keep_in_tray: bool,
    /// Live updates were not started because this is a login start (Linux: the helper asks
    /// for a password).
    live_paused: bool,
    /// `quit` has run: its window removal re-enters it through the window-closed hook.
    quitting: bool,
    /// Settings problems found at startup, shown by the first window.
    problems: Vec<String>,
    /// How the Explorer looked when the last window closed to the tray; the next window starts there.
    pub remembered: Option<crate::app::Remembered>,
    /// The main window and its Shell, while one is open.
    main: Option<(AnyWindowHandle, WeakEntity<crate::app::Shell>)>,
    /// The Launcher's global shortcut.
    pub shortcut: Entity<Shortcut>,
}

impl Global for Host {}

/// What a new window needs from the host.
pub struct Attached {
    pub wake: Receiver<()>,
    pub mounts: Receiver<Vec<VolumeInfo>>,
    pub problems: Vec<String>,
}

impl Host {
    /// Starts the Engine, the tray, the engine socket (when `socket` is bound) and the loops that
    /// serve them, and registers the host. Opens the first window unless this is a login start
    /// with a tray to wait in.
    pub fn start(
        settings: &Settings,
        categories: CategoryMap,
        volumes: Vec<VolumeInfo>,
        problems: Vec<String>,
        login: bool,
        socket: Option<ve_engine::socket::Listener>,
        cx: &mut App,
    ) {
        let wires = Arc::new(Mutex::new(Wires::default()));
        let repaint: Repaint = {
            let wires = wires.clone();
            Arc::new(move || {
                // One pending wake-up is enough: the window then reads everything that changed.
                if let Some(wake) = &wires.lock().wake {
                    let _ = wake.try_send(());
                }
            })
        };
        let indexed: Vec<VolumeInfo> = volumes.iter().filter(|v| settings.is_indexed(v)).cloned().collect();
        let paused = login && cfg!(target_os = "linux") && settings.has(Kind::LiveHelper);
        let config = Config {
            index_path: ve_core::paths::index_path(),
            mounted: volumes.clone(),
            volumes: indexed.clone(),
            remotes: settings.remotes.clone(),
            intervals: settings.intervals(&indexed),
            categories: categories.clone(),
            live_helper: settings.has(Kind::LiveHelper) && !paused,
        };
        let engine = Engine::start(config, repaint.clone());
        engine.set_duplicate_exclusions(settings.duplicate_exclusions.clone());
        engine.set_remote_names(&settings.remote_names);
        engine.perf.set_recording(settings.keep_in_tray);
        // The Engine holds the Permissions; a revoke from any client is undone and saved here.
        engine.permissions().load(settings.permissions.clone());
        engine.permissions().set_hooks(Hooks {
            remove_login_entry: Box::new(|| crate::autostart::set(false)),
            save: Box::new(Settings::save_permissions),
        });
        // An agent's request for a Module is announced on the desktop; Settings → Permissions lists it.
        engine.agents().set_on_request(Box::new(crate::agent_notice::show));
        engine.proposals().set_on_proposal(Box::new(crate::agent_notice::show_proposal));
        let engine = Arc::new(engine);

        let (actions, chosen) = async_channel::unbounded::<TrayAction>();
        // A client's `show` (a second launch of the app) opens the window as the tray's Open does;
        // its `launcher` (`view-everything --launcher`) opens the Launcher as the tray's does; its
        // `ui` (`ve ui`) waits for the open window to run the command on the UI thread.
        let ui_requests = socket.map(|listener| {
            let actions = actions.clone();
            let show = Arc::new(move |surface| {
                let action = match surface {
                    ve_engine::socket::Surface::Window => TrayAction::Open,
                    ve_engine::socket::Surface::Launcher => TrayAction::Launcher,
                };
                let _ = actions.send_blocking(action);
            });
            let (requests, received) = async_channel::unbounded::<UiRequest>();
            let window: ui::Handler = Arc::new(move |command: ui::Command| -> Result<ui::Status, String> {
                let (reply, answer) = std::sync::mpsc::sync_channel(1);
                if requests.send_blocking((command, reply)).is_err() {
                    return Err(ui::NO_WINDOW.to_owned());
                }
                answer
                    .recv_timeout(UI_TIMEOUT)
                    .unwrap_or_else(|_| Err("the window did not answer in time".to_owned()))
            });
            ve_engine::socket::serve(listener, engine.clone(), show, window);
            received
        });
        let tray = Tray::start(
            actions,
            TrayState {
                tasks: Vec::new(),
                live_paused: paused,
                tasks_paused: false,
            },
        );
        let has_tray = tray.is_some();
        let shortcut = Shortcut::start(&settings.launcher_shortcut, launcher::toggle, cx);
        cx.set_global(Host {
            engine,
            categories,
            volumes,
            repaint,
            wires,
            tray,
            keep_in_tray: settings.keep_in_tray,
            live_paused: paused,
            quitting: false,
            problems,
            remembered: None,
            main: None,
            shortcut,
        });

        // Quitting by any path (tray, update, the last window closing) saves the Index.
        cx.on_app_quit(|cx| {
            let host = cx.global_mut::<Host>();
            host.tray = None;
            host.engine.shutdown();
            async {}
        })
        .detach();
        // Closing the main window quits unless the app stays in the tray; the Launcher closing
        // never does.
        cx.on_window_closed(|cx, _| {
            let Some(main) = cx.global::<Host>().main_window() else {
                return;
            };
            if cx.windows().contains(&main) {
                return;
            }
            let host = cx.global_mut::<Host>();
            host.main = None;
            if !host.stays_in_tray() {
                Host::quit(cx);
            }
        })
        .detach();

        cx.spawn(async move |cx| {
            while let Ok(action) = chosen.recv().await {
                cx.update(|cx| Host::act(action, cx));
            }
        })
        .detach();
        if let Some(received) = ui_requests {
            cx.spawn(async move |cx| {
                while let Ok((command, reply)) = received.recv().await {
                    let answer = cx.update(|cx| Host::run_ui(command, cx));
                    let _ = reply.send(answer);
                }
            })
            .detach();
        }
        if has_tray {
            cx.spawn(async move |cx| {
                let mut shown = TrayState {
                    tasks: Vec::new(),
                    live_paused: paused,
                    tasks_paused: false,
                };
                loop {
                    cx.background_executor().timer(TRAY_REFRESH).await;
                    cx.update(|cx| {
                        let host = cx.global::<Host>();
                        let running = host.engine.shared.tasks.running();
                        let now = TrayState {
                            tasks_paused: running.iter().any(|t| t.paused),
                            tasks: running.into_iter().map(|t| t.label).collect(),
                            live_paused: host.live_paused,
                        };
                        if now != shown {
                            if let Some(tray) = &host.tray {
                                tray.update(now.clone());
                            }
                            shown = now;
                        }
                    });
                }
            })
            .detach();
        }
        Self::watch_mounts(cx);

        match (login, has_tray) {
            // A login start waits in the tray until the user opens the window.
            (true, true) => {}
            // No tray to wait in: the window opens normally but the app is not brought to the
            // front. It is never minimized, as nothing could be sure to restore it.
            (true, false) => {
                Self::open_window(cx);
            }
            (false, _) => {
                Self::open_window(cx);
                cx.activate(true);
            }
        }
    }

    /// The main window, while one is open.
    fn main_window(&self) -> Option<AnyWindowHandle> {
        self.main.as_ref().map(|(window, _)| *window)
    }

    /// Quits with the window and tray icon gone first: saving the Index can take seconds, and
    /// an app that looks frozen meanwhile is worse than one that has already vanished.
    pub fn quit(cx: &mut App) {
        if std::mem::replace(&mut cx.global_mut::<Host>().quitting, true) {
            return;
        }
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        cx.global_mut::<Host>().tray = None;
        // Let the window removal reach the screen before the save blocks this thread.
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    /// Whether closing the last window leaves the app running.
    fn stays_in_tray(&self) -> bool {
        self.keep_in_tray && self.tray.is_some()
    }

    /// Whether a tray icon is showing.
    pub fn has_tray(&self) -> bool {
        self.tray.is_some()
    }

    pub fn set_keep_in_tray(&mut self, on: bool) {
        self.keep_in_tray = on;
    }

    /// Live updates are waiting for the user to start them (a login start).
    pub fn live_paused(&self) -> bool {
        self.live_paused
    }

    /// The user turned Live updates off (or on) in Settings: nothing is paused any more, and
    /// the setting decides.
    pub fn live_setting_changed(&mut self, on: bool) {
        // A paused login start is over either way. Turning Live updates on then starts them
        // (the window skipped the helper call while paused); off leaves nothing to stop.
        if std::mem::replace(&mut self.live_paused, false) && on {
            self.engine.set_live_helper(true);
        }
    }

    /// Starts the Live updates a login start held back, if the helper's Permission is still held
    /// (another client may have revoked it meanwhile).
    pub fn start_live(cx: &mut App) {
        let host = cx.global_mut::<Host>();
        if !std::mem::replace(&mut host.live_paused, false) {
            return;
        }
        if host.engine.permissions().has(Kind::LiveHelper) {
            host.engine.set_live_helper(true);
        }
        (host.repaint)();
    }

    fn act(action: TrayAction, cx: &mut App) {
        match action {
            TrayAction::Open => {
                Self::open_window(cx);
                cx.activate(true);
            }
            TrayAction::SyncNow => cx.global::<Host>().engine.sync_now(),
            TrayAction::StartLive => Self::start_live(cx),
            TrayAction::Launcher => launcher::toggle(cx),
            TrayAction::RunAnyway => cx.global::<Host>().engine.shared.tasks.run_anyway_all(),
            TrayAction::Quit => Host::quit(cx),
        }
    }

    /// Runs a `ve ui` command in the main window and answers with the window's status after it.
    /// With no window open (the app runs in the tray) it does nothing and says so.
    fn run_ui(command: ui::Command, cx: &mut App) -> Result<ui::Status, String> {
        let no_window = || ui::NO_WINDOW.to_owned();
        let Some((window, shell)) = cx.global::<Host>().main.clone() else {
            return Err(no_window());
        };
        let Some(shell) = shell.upgrade() else {
            return Err(no_window());
        };
        window
            .update(cx, |_, window, cx| {
                shell.update(cx, |shell, cx| shell.run(command, window, cx).map(|()| shell.status(window, cx)))
            })
            .unwrap_or_else(|_| Err(no_window()))
    }

    /// Shows the main window: raises the open one or builds a new one bound to this host.
    pub fn open_window(cx: &mut App) -> Option<AnyWindowHandle> {
        if let Some(window) = cx.global::<Host>().main_window()
            && window.update(cx, |_, window, _| window.activate_window()).is_ok()
        {
            return Some(window);
        }
        // What the user changed while no window was open is in the file.
        let mut problems = std::mem::take(&mut cx.global_mut::<Host>().problems);
        let settings = Settings::load().unwrap_or_else(|e| {
            let problem = format!("Settings ignored: {e}");
            if !problems.contains(&problem) {
                problems.push(problem);
            }
            Settings::default()
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1440.), px(900.)), cx))),
            window_min_size: Some(size(px(720.), px(480.))),
            titlebar: Some(TitlebarOptions {
                title: Some(ve_ui_model::APP_NAME.into()),
                ..Default::default()
            }),
            app_id: Some(ve_ui_model::APP_ID.into()),
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, |window, cx| {
            let attached = cx.global::<Host>().attach(problems);
            cx.new(|cx| crate::app::Shell::new(settings, attached, window, cx))
        });
        match opened {
            Ok((window, shell)) => {
                cx.global_mut::<Host>().main = Some((window, shell.downgrade()));
                Some(window)
            }
            Err(e) => {
                eprintln!("Could not open the window: {e}");
                None
            }
        }
    }

    /// Shift+Enter in the Launcher: shows the Entry at `path` in Browse in the main window,
    /// opening one if none is.
    pub fn show_in_browse(path: &Path, cx: &mut App) {
        let Some(window) = Self::open_window(cx) else { return };
        cx.activate(true);
        let Some(shell) = cx.global::<Host>().main.as_ref().and_then(|(_, shell)| shell.upgrade()) else {
            return;
        };
        let _ = window.update(cx, |_, window, cx| {
            shell.update(cx, |shell, cx| shell.show_path_in_browse(path, window, cx))
        });
    }

    /// Connects a new window's wake-ups, replacing the previous window's.
    fn attach(&self, problems: Vec<String>) -> Attached {
        let (wake, woken) = async_channel::bounded::<()>(1);
        let (mounts, mounted) = async_channel::unbounded();
        {
            let mut wires = self.wires.lock();
            wires.wake = Some(wake);
            wires.mounts = Some(mounts);
        }
        Attached {
            wake: woken,
            mounts: mounted,
            problems,
        }
    }

    /// Follows Volumes mounting and unmounting for as long as the app runs. A window applies the
    /// change itself (offers, dialogs); with none open the Engine is told directly.
    fn watch_mounts(cx: &mut App) {
        #[cfg(feature = "bench")]
        if std::env::var_os("VE_BENCH_MOUNT").is_some() || std::env::var_os("VE_FAKE_SHARE").is_some() {
            return;
        }
        let (mounts, mounted) = async_channel::unbounded::<Vec<VolumeInfo>>();
        ve_scan::watch::watch(cx.global::<Host>().volumes.clone(), move |now| {
            let _ = mounts.send_blocking(now);
        });
        cx.spawn(async move |cx| {
            while let Ok(now) = mounted.recv().await {
                cx.update(|cx| {
                    let host = cx.global_mut::<Host>();
                    host.volumes = now.clone();
                    let window = host.wires.lock().mounts.as_ref().map(|m| m.try_send(now.clone()));
                    if matches!(window, Some(Ok(()))) {
                        return;
                    }
                    let settings = Settings::load().unwrap_or_default();
                    let indexed: Vec<VolumeInfo> = now.iter().filter(|v| settings.is_indexed(v)).cloned().collect();
                    host.engine.set_volumes(now, indexed.clone(), settings.remotes.clone());
                    host.engine.set_remote_names(&settings.remote_names);
                    host.engine.set_intervals(settings.intervals(&indexed));
                });
            }
        })
        .detach();
    }
}
