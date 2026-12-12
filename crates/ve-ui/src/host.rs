//! The app around the window (ADR-0012, ADR-0016): the single-instance engine socket, the
//! Engine, the sampler that hands its readings to the window, and the socket's `ui` method,
//! which runs `ve ui` commands on the window's UI thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use rune::AppHandle;
use ve_engine::permissions::Hooks;
use ve_engine::socket::{self, Claim, Listener, Surface};
use ve_engine::ui::{self, Command, Page, Selection};
use ve_engine::{Config, Engine};
use ve_ui_model::settings::Settings;

use crate::commands;
use crate::launcher::{self, Launcher};
use crate::state::{Reading, State};

/// How long a `ve ui` command waits for the window to run it.
const UI_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest the sampler waits between readings while nothing wakes it.
const SAMPLE_EVERY: Duration = Duration::from_millis(500);

/// The single-instance rule (ADR-0016): the first launch binds the engine socket and hosts the
/// Engine; a later one asks it to show its window and exits here. A socket that cannot be bound
/// is a problem to show, not a reason not to start.
pub fn single_instance(login: bool, problems: &mut Vec<String>) -> Option<Listener> {
    let path = socket::path()?;
    match socket::claim(&path) {
        Ok(Claim::Host(listener)) => Some(listener),
        Ok(Claim::Running(_)) if login => std::process::exit(0),
        Ok(Claim::Running(mut app)) => match app.call("show", Default::default()) {
            Ok(_) => std::process::exit(0),
            Err(e) => {
                eprintln!("View Everything is already running but did not show its window: {e}");
                std::process::exit(1)
            }
        },
        Ok(Claim::Incompatible(reason)) => {
            eprintln!("Another version of View Everything is running ({reason}); quit it first.");
            std::process::exit(1)
        }
        Err(e) => {
            problems.push(format!(
                "The engine socket {} could not be opened ({e}): `ve` reads the saved Index instead, and launching the app again starts a second copy",
                path.display()
            ));
            None
        }
    }
}

/// Whether a start holds Live updates back: a login start on Linux with the helper's Permission
/// held, where starting `ve-fanotify` would ask for a password the moment the user logs in.
/// The Overview and the tray offer Start ([`start_live`]).
pub fn hold_live_at_login(settings: &Settings, login: bool) -> bool {
    login && cfg!(target_os = "linux") && settings.has(ve_engine::permissions::Kind::LiveHelper)
}

/// Starts the Live updates a login start held back, if the helper's Permission is still held
/// (another client may have revoked it meanwhile).
pub fn start_live(s: &mut State) {
    if !end_live_pause(s) {
        return;
    }
    if let Some(engine) = &s.engine
        && engine.permissions().has(ve_engine::permissions::Kind::LiveHelper)
    {
        engine.set_live_helper(true);
    }
}

/// Ends a login start's hold on Live updates without starting them (Settings decides now):
/// whether one was held.
pub fn end_live_pause(s: &mut State) -> bool {
    let held = std::mem::replace(&mut s.live_paused, false);
    if held {
        crate::tray::show_live_paused(false);
    }
    held
}

/// Starts the Engine with the user's Settings and the Volumes mounted now. `repaint` runs
/// whenever something the window shows changed. `hold_live`: leave Live updates off for now
/// ([`hold_live_at_login`]).
pub fn start_engine(settings: &Settings, categories: ve_core::CategoryMap, hold_live: bool, repaint: ve_engine::Repaint) -> Arc<Engine> {
    let mounted = volumes();
    let indexed: Vec<_> = mounted.iter().filter(|v| settings.is_indexed(v)).cloned().collect();
    let config = Config {
        index_path: ve_core::paths::index_path(),
        mounted,
        intervals: settings.intervals(&indexed),
        volumes: indexed,
        remotes: settings.remotes.clone(),
        categories,
        live_helper: settings.has(ve_engine::permissions::Kind::LiveHelper) && !hold_live,
    };
    let engine = Engine::start(config, repaint);
    engine.set_duplicate_exclusions(settings.duplicate_exclusions.clone());
    engine.set_remote_names(&settings.remote_names);
    engine.perf.set_recording(settings.keep_in_tray);
    engine.permissions().load(settings.permissions.clone());
    engine.permissions().set_hooks(Hooks {
        remove_login_entry: Box::new(|| ve_ui_model::autostart::set(false)),
        save: Box::new(Settings::save_permissions),
    });
    engine.agents().set_on_request(Box::new(ve_ui_model::agent_notice::show));
    engine
        .proposals()
        .set_on_proposal(Box::new(ve_ui_model::agent_notice::show_proposal));
    Arc::new(engine)
}

/// The Volumes mounted now. With the `bench` feature: only `VE_BENCH_MOUNT`'s synthetic Volume
/// (examples/gen_index.rs) when set, only the mount points listed in `VE_VOLUMES`, and a network
/// share at `VE_FAKE_SHARE` that is not really there (screenshots).
fn volumes() -> Vec<ve_scan::VolumeInfo> {
    #[cfg_attr(not(feature = "bench"), allow(unused_mut))]
    let mut volumes = ve_scan::discover_volumes();
    #[cfg(feature = "bench")]
    {
        if let Some(mount) = std::env::var_os("VE_BENCH_MOUNT") {
            volumes = vec![ve_scan::VolumeInfo {
                mount: mount.into(),
                identity: "bench".into(),
                fs_type: "ext4".into(),
                label: "bench".into(),
                removable: false,
                network: false,
                read_only: true,
            }];
        }
        if let Ok(list) = std::env::var("VE_VOLUMES") {
            volumes.retain(|v| list.split(',').any(|m| v.mount == std::path::Path::new(m)));
        }
        if let Some(mount) = std::env::var_os("VE_FAKE_SHARE") {
            volumes.push(ve_scan::VolumeInfo {
                mount: mount.into(),
                identity: "nfs:nas.local:/export".into(),
                fs_type: "nfs4".into(),
                label: "nas.local:/export".into(),
                removable: false,
                network: true,
                read_only: false,
            });
        }
    }
    volumes
}

/// Wakes the sampler: the Engine's repaint.
#[derive(Clone, Default)]
pub struct Sampler {
    dirty: Arc<AtomicBool>,
    thread: Arc<OnceLock<thread::Thread>>,
}

impl Sampler {
    pub fn repaint(&self) -> ve_engine::Repaint {
        let me = self.clone();
        Arc::new(move || {
            me.dirty.store(true, Ordering::Release);
            if let Some(t) = me.thread.get() {
                t.unpark();
            }
        })
    }

    /// Reads the Engine off the UI thread whenever it repaints (at most every `SAMPLE_EVERY`
    /// otherwise, for the clock in the status strip) and hands each changed reading to the window.
    pub fn run(self, engine: Arc<Engine>, app: AppHandle<State>) {
        let handle = thread::Builder::new()
            .name("ve-ui sampler".into())
            .spawn(move || {
                let mut shown = Reading::default();
                loop {
                    self.dirty.store(false, Ordering::Release);
                    let now = Reading::read(&engine);
                    if now != shown {
                        shown = now.clone();
                        app.update_if(move |s, _| {
                            let changed = s.reading != now;
                            s.reading = now;
                            changed
                        });
                    }
                    if !self.dirty.load(Ordering::Acquire) {
                        thread::park_timeout(SAMPLE_EVERY);
                    }
                }
            })
            .expect("spawning the sampler thread");
        let _ = self.thread.set(handle.thread().clone());
    }
}

/// What the window runs for one `ui` call.
enum Step {
    Run(Command),
    Show(Page, Selection),
}

/// Runs `f` on the window's UI thread and waits for its answer.
fn on_window<T: Send + 'static>(
    app: &AppHandle<State>,
    f: impl FnOnce(&mut State) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (reply, answer) = sync_channel(1);
    app.update(move |s, _| {
        let _ = reply.send(f(s));
    });
    answer
        .recv_timeout(UI_TIMEOUT)
        .unwrap_or_else(|_| Err("the window did not answer in time".to_owned()))
}

/// Serves the engine socket: `show` opens the window, `launcher` opens the Launcher (or closes
/// it when open), `ui` runs a command on the window.
pub fn serve(listener: Listener, engine: Arc<Engine>, app: AppHandle<State>, launcher: AppHandle<Launcher>) {
    let engine_for_ui = engine.clone();
    let show: socket::Show = {
        let app = app.clone();
        Arc::new(move |surface| match surface {
            Surface::Window => app.open(),
            Surface::Launcher => launcher::toggle(&launcher),
        })
    };
    let window: ui::Handler = Arc::new(move |command| -> Result<ui::Status, String> {
        if !app.is_visible() {
            return Err(ui::NO_WINDOW.to_owned());
        }
        // `select` reads the Index, whose lock a Sync can hold: resolve it here, off the UI
        // thread, at the window's Moment, then hand the window only the answer.
        let step = match command {
            Command::Select(target) => {
                let moment = on_window(&app, |s| Ok(s.moment))?;
                let (page, selection) = commands::resolve(&engine_for_ui, target, moment)?;
                Step::Show(page, selection)
            }
            other => Step::Run(other),
        };
        on_window(&app, move |s| {
            match step {
                Step::Show(page, selection) => commands::show(s, page, selection),
                Step::Run(command) => commands::run(s, command)?,
            }
            Ok(commands::status(s))
        })
    });
    socket::serve(listener, engine, show, window);
}
