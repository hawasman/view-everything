//! Settings: which Locations are indexed and how often they sync, the Remotes, the theme, the
//! Cleaner's age limits, the Duplicate Exclusions, Live updates, the background, the Launcher's
//! shortcut, every Permission granted (with Revoke) and Updates. Changes save as they are made,
//! and the Engine is told at once.
//!
//! The page keeps the user's [`Settings`] ([`SettingsPage`], `State::settings`). What it shows
//! from the Index (Offline Locations, each Remote's Last Synced, what is syncing, the mounted
//! Volumes) and the Permissions arrive in the sampler's reading ([`Reading`]), never read here.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, Once};
use std::time::Duration;

use rune::{AppHandle, Cx, El, ScrollSpec, TextEdit, Tx, col, text};
use ve_core::CategoryMap;
use ve_engine::Engine;
use ve_engine::permissions::{Kind, Permission};
use ve_engine::ui::Page;
use ve_scan::VolumeInfo;
use ve_ui_model::settings::Settings;

use super::PageDef;
use crate::controls;
use crate::launcher::{Launcher, ShortcutStatus};
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets;

mod locations;
mod permissions;
mod remote;
mod sections;
pub use remote::RemoteDialog;
pub use sections::capture_shortcut;

pub const PAGE: PageDef = PageDef {
    page: Page::Settings,
    title: "Settings",
    rail: None,
    group: None,
    has_query: false,
    foot: true,
    shown: super::always,
    view,
    lane: None,
    facts: None,
    inspector_body: None,
};

/// How often the mounted Volumes are looked up again (a plugged-in drive appears within this).
const MOUNTS_EVERY: Duration = Duration::from_secs(5);
/// How long typing in the Duplicate Exclusions pauses before they are saved.
const EXCLUSIONS_DEBOUNCE: Duration = Duration::from_millis(400);
/// How often the daily update check looks whether it is due.
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(3600);

/// The select whose menu is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Menu {
    /// The default sync interval.
    Default,
    /// A Volume's sync interval, by identity.
    Volume(String),
    /// A Remote's sync interval, by identity.
    Remote(String),
    /// The Remote dialog's sync interval.
    Dialog,
    TempDays,
    BuildDays,
}

/// What the Settings page keeps: the user's Settings and what is being typed or done in it.
pub struct SettingsPage {
    pub settings: Settings,
    /// Runs work off the UI thread and hands its answer back; `None` in a headless run.
    handle: Option<AppHandle<State>>,
    /// A system tray was found, so closing the window can keep the app in it.
    has_tray: bool,
    /// Why the last change could not be saved or applied.
    problem: Option<String>,
    menu: Option<Menu>,
    exclusions: TextEdit,
    /// Why the typed Duplicate Exclusions are not a usable Query.
    exclusions_error: Option<String>,
    /// Counts edits of the Duplicate Exclusions, so only the last one's pause saves them.
    exclusions_typed: u64,
    shortcut: TextEdit,
    shortcut_error: Option<String>,
    /// The shortcut field is taking key presses as the new shortcut; holds the text it had
    /// before, which Esc puts back.
    capturing: Option<String>,
    /// What the desktop made of the Launcher's shortcut.
    shortcut_status: ShortcutStatus,
    /// Binds a changed shortcut at once; `None` in a headless run and in tests.
    launcher: Option<AppHandle<Launcher>>,
    /// The category names a Query may use, read once.
    categories: CategoryMap,
    /// A start-at-login change is in flight.
    login_busy: bool,
    pub remote: RemoteDialog,
    /// What the last update check found.
    update_status: String,
}

impl Default for SettingsPage {
    fn default() -> SettingsPage {
        SettingsPage::new(Settings::default(), false, None)
    }
}

impl SettingsPage {
    /// The page for `settings`. `handle` runs work off the UI thread (none in a headless run, which
    /// then never saves or checks for updates).
    pub fn new(settings: Settings, has_tray: bool, handle: Option<AppHandle<State>>) -> SettingsPage {
        let categories = ve_ui_model::settings::load_categories().unwrap_or_else(|_| CategoryMap::builtin());
        if let Some(handle) = &handle {
            watch_for_updates(handle.clone());
        }
        SettingsPage {
            exclusions: TextEdit::new(&settings.duplicate_exclusions),
            shortcut: TextEdit::new(&settings.launcher_shortcut),
            settings,
            handle,
            has_tray,
            problem: None,
            menu: None,
            exclusions_error: None,
            exclusions_typed: 0,
            shortcut_error: None,
            capturing: None,
            shortcut_status: ShortcutStatus::Pending,
            launcher: None,
            categories,
            login_busy: false,
            remote: RemoteDialog::default(),
            update_status: String::new(),
        }
    }

    /// Lets a changed shortcut be bound at once by the Launcher.
    pub fn with_launcher(mut self, launcher: AppHandle<Launcher>) -> SettingsPage {
        self.launcher = Some(launcher);
        self
    }

    /// What the desktop made of the Launcher's shortcut, from [`crate::launcher::bind_shortcut`].
    pub fn shortcut_reported(&mut self, status: ShortcutStatus) {
        self.shortcut_status = status;
    }

    /// Asks the desktop again what the shortcut opens, when it did not open the Launcher: the
    /// main window gaining focus may be the return from the desktop's shortcut settings.
    pub fn recheck_shortcut(&self) {
        let waiting = matches!(
            self.shortcut_status,
            ShortcutStatus::InDesktop { .. } | ShortcutStatus::Refused(crate::launcher::Refusal::Held { .. })
        );
        let (true, Some(main)) = (waiting, self.handle.clone()) else {
            return;
        };
        crate::launcher::recheck_shortcut(&self.settings.launcher_shortcut, move |status| {
            main.update(move |s: &mut State, _| s.settings.shortcut_reported(status));
        });
    }
}

/// An agent's request waiting for approval, as Settings lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asking {
    pub code: String,
    pub agent: String,
    pub module: String,
    pub kind: Kind,
    /// "read Files", "make Proposals in Files".
    pub what: String,
    /// Unix seconds.
    pub expires_at: i64,
}

/// What Settings shows from the Engine, read off the UI thread by the sampler.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// The Volumes mounted now; `None` until they were first looked up.
    pub mounted: Option<Vec<VolumeInfo>>,
    /// Offline Locations: identity and last mount path.
    pub offline: Vec<(String, PathBuf)>,
    /// Last Synced of each Remote, by identity.
    pub remote_synced: HashMap<String, Option<i64>>,
    /// Identities of the Locations syncing now.
    pub syncing: HashSet<String>,
    pub permissions: Vec<Permission>,
    pub asking: Vec<Asking>,
}

impl Reading {
    /// Reads the Engine, with the Index's read lock `index` already held. Never on the UI thread.
    pub fn read(engine: &Engine, index: &ve_core::Index, now: i64) -> Reading {
        let mounts = engine.shared.syncing_mounts();
        let mut offline = Vec::new();
        let mut remote_synced = HashMap::new();
        let mut syncing = HashSet::new();
        for (_, v) in index.volumes() {
            if !v.online {
                offline.push((v.identity.clone(), v.mount.clone()));
            } else if mounts.contains(&v.mount) {
                syncing.insert(v.identity.clone());
            }
            if v.is_remote() {
                remote_synced.insert(v.identity.clone(), v.last_synced);
            }
        }
        Reading {
            mounted: mounted(),
            offline,
            remote_synced,
            syncing,
            permissions: engine.permissions().list(),
            asking: asking(engine, now),
        }
    }
}

/// The agents' requests waiting for approval at `now`.
fn asking(engine: &Engine, now: i64) -> Vec<Asking> {
    engine
        .agents()
        .pending(now)
        .into_iter()
        .map(|r| Asking {
            what: r.what(),
            code: r.code,
            agent: r.agent,
            module: r.module,
            kind: r.kind,
            expires_at: r.expires_at,
        })
        .collect()
}

/// The Volumes mounted now, as a thread of their own last found them (every [`MOUNTS_EVERY`]):
/// looking them up can wait on a slow mount, and the sampler calls this with the Index's read
/// lock held. `None` until the first look-up ends.
fn mounted() -> Option<Vec<VolumeInfo>> {
    static FOUND: Mutex<Option<Vec<VolumeInfo>>> = Mutex::new(None);
    static LOOKING: Once = Once::new();
    LOOKING.call_once(|| {
        let _ = rune::task::spawn("mounted Volumes", || {
            loop {
                let volumes = ve_scan::discover_volumes();
                *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = Some(volumes);
                rune::task::sleep(MOUNTS_EVERY);
            }
        });
    });
    FOUND.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn view(s: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    let page = &s.settings;
    let mut body = col()
        .key("settings/scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .gap(theme::PAD)
        .pr(theme::GAP)
        .child(locations::view(s, p))
        .child(sections::theme(s, p))
        .child(sections::cleaner(page, p))
        .child(sections::duplicates(page, p));
    if cfg!(target_os = "linux") {
        body = body.child(sections::live_updates(s, p));
    }
    body = body
        .child(sections::background(s, p))
        .child(sections::launcher(page, p))
        .child(permissions::view(s, p))
        .child(sections::updates(page, p));
    let mut root = col()
        .key("page/settings")
        .w_full()
        .h_full()
        .min_h(0.0)
        .gap(theme::GAP)
        .child(widgets::page_title(PAGE.title, p))
        .child(widgets::caption(&summary(s), p));
    if let Some(problem) = &page.problem {
        root = root.child(
            text(problem.as_str())
                .key("settings/problem")
                .w_full()
                .wrap()
                .font(theme::BODY)
                .color(p.warning),
        );
    }
    root = root.child(body);
    // Menus and the dialog go at the page's root: inside the scroll area they would be clipped.
    if let Some(menu) = &page.menu {
        root = root.child(menu_view(s, menu, p));
    }
    if page.remote.open {
        root = root.child(remote::view(page, cx.window_size(), p));
    }
    root
}

/// "2 of 3 Volumes are indexed, plus 1 Remote. Changes save as you make them."
fn summary(s: &State) -> String {
    let settings = &s.settings.settings;
    let mounted = s.reading.settings.mounted.as_deref().unwrap_or_default();
    let indexed = mounted.iter().filter(|v| settings.is_indexed(v)).count();
    let remotes = match settings.remotes.len() {
        0 => String::new(),
        1 => ", plus 1 Remote".to_owned(),
        n => format!(", plus {n} Remotes"),
    };
    format!(
        "{indexed} of {} Volumes are indexed{remotes}. Changes save as you make them.",
        mounted.len()
    )
}

/// A section: its title and what it is for, then its card keyed `settings/<key>/card`.
fn section(key: &str, title: &str, note: &str, card: El, p: &Palette) -> El {
    col()
        .key(format!("settings/{key}"))
        .w_full()
        .gap(theme::INNER)
        .child(text(title).font(theme::SECTION).color(p.text))
        .child(text(note).w_full().wrap().font(theme::BODY).color(p.muted))
        .child(
            col()
                .key(format!("settings/{key}/card"))
                .w_full()
                .mt(theme::TIGHT)
                .padding(theme::CARD_PAD)
                .radius(theme::RADIUS_CARD)
                .fill(p.surface)
                .border(1.0, p.border)
                .child(card),
        )
}

/// The refresh choices, in minutes; 0 is Manual (never synced while running).
const REFRESH_CHOICES: [u64; 6] = [15, 30, 60, 120, 360, 0];
/// The Cleaner's age limit choices, in days.
const DAY_CHOICES: [u64; 7] = [1, 3, 7, 14, 30, 60, 90];

/// The refresh choices, plus `minutes` if it is not one of them (before Manual).
fn refresh_items(minutes: u64) -> Vec<u64> {
    let mut items: Vec<u64> = REFRESH_CHOICES.into();
    if !items.contains(&minutes) {
        items.insert(items.len() - 1, minutes);
    }
    items
}

/// The day choices, plus `days` if it is not one of them, in order.
fn day_items(days: u64) -> Vec<u64> {
    let mut items: Vec<u64> = DAY_CHOICES.into();
    if !items.contains(&days) {
        items.push(days);
        items.sort_unstable();
    }
    items
}

fn every_label(minutes: u64) -> String {
    match minutes {
        0 => "Manual".to_owned(),
        m if m % 60 == 0 => format!("{} h", m / 60),
        m => format!("{m} min"),
    }
}

fn days_label(days: u64) -> String {
    match days {
        1 => "1 day".to_owned(),
        d => format!("{d} days"),
    }
}

/// The select for `menu`, showing `value`.
fn select(menu: Menu, label: &str, value: u64, page: &SettingsPage, p: &Palette) -> El {
    let shown = match menu {
        Menu::TempDays | Menu::BuildDays => days_label(value),
        _ => every_label(value),
    };
    let open = page.menu.as_ref() == Some(&menu);
    let key = menu_key(&menu);
    controls::select(&key, label, &shown, open, p, move |s: &mut State, _: &mut Tx| {
        s.settings.menu = if s.settings.menu.as_ref() == Some(&menu) {
            None
        } else {
            Some(menu.clone())
        };
    })
}

fn menu_key(menu: &Menu) -> String {
    match menu {
        Menu::Default => "settings/every/default".to_owned(),
        Menu::Volume(id) => format!("settings/every/volume/{id}"),
        Menu::Remote(id) => format!("settings/every/remote/{id}"),
        Menu::Dialog => "remote/every".to_owned(),
        Menu::TempDays => "settings/cleaner/temp".to_owned(),
        Menu::BuildDays => "settings/cleaner/build".to_owned(),
    }
}

/// The value `menu`'s select shows now.
fn menu_value(page: &SettingsPage, mounted: &[VolumeInfo], menu: &Menu) -> u64 {
    let s = &page.settings;
    match menu {
        Menu::Default => s.refresh_minutes,
        Menu::Volume(id) => mounted
            .iter()
            .find(|v| v.identity == *id)
            .map_or(s.refresh_minutes, |v| s.refresh_minutes_for(v)),
        Menu::Remote(id) => s
            .remotes
            .iter()
            .find(|r| r.identity() == *id)
            .map_or(0, |r| s.remote_refresh_minutes(r)),
        Menu::Dialog => page.remote.minutes,
        Menu::TempDays => s.cleaner_temp_days,
        Menu::BuildDays => s.cleaner_build_days,
    }
}

/// The open menu of a select.
fn menu_view(s: &State, menu: &Menu, p: &Palette) -> El {
    let page = &s.settings;
    let mounted = s.reading.settings.mounted.as_deref().unwrap_or_default();
    let value = menu_value(page, mounted, menu);
    let (items, label): (Vec<u64>, fn(u64) -> String) = match menu {
        Menu::TempDays | Menu::BuildDays => (day_items(value), days_label),
        _ => (refresh_items(value), every_label),
    };
    let chosen = items.iter().position(|v| *v == value).unwrap_or(0);
    let labels: Vec<String> = items.iter().map(|v| label(*v)).collect();
    let picked = menu.clone();
    controls::select_menu(
        &menu_key(menu),
        &labels,
        chosen,
        p,
        move |s: &mut State, i, tx: &mut Tx| {
            s.settings.menu = None;
            pick(s, &picked, items[i], tx);
        },
        |s: &mut State| s.settings.menu = None,
    )
}

/// Stores `value` for the select `menu`.
fn pick(s: &mut State, menu: &Menu, value: u64, tx: &mut Tx) {
    let settings = &mut s.settings.settings;
    match menu {
        Menu::Default => settings.refresh_minutes = value,
        Menu::Volume(id) | Menu::Remote(id) => {
            settings.volume_refresh_minutes.insert(id.clone(), value);
        }
        Menu::Dialog => {
            s.settings.remote.minutes = value;
            return;
        }
        Menu::TempDays => settings.cleaner_temp_days = value,
        Menu::BuildDays => settings.cleaner_build_days = value,
    }
    commit(s, tx);
}

/// Saves the settings and tells the Engine and the window what changed.
fn commit(s: &mut State, tx: &mut Tx) {
    save(s);
    apply(s, tx);
}

/// Writes the settings, with the Permissions as the Engine holds them. A headless run (no
/// Engine) never writes the user's settings.
fn save(s: &mut State) {
    let Some(engine) = s.engine.clone() else { return };
    let saved = s.settings.settings.save(|| engine.permissions().list());
    s.settings.problem = saved.err().map(|e| format!("Could not save settings: {e}"));
    if s.settings.problem.is_none() {
        // Saved, so the settings file read at startup has been replaced.
        s.startup_problems.retain(|p| !p.starts_with("Settings ignored"));
    }
}

/// Tells the Engine and the window what the settings are now.
fn apply(s: &mut State, tx: &mut Tx) {
    let settings = &s.settings.settings;
    if s.theme != settings.theme {
        s.theme = settings.theme;
        tx.set_color_scheme(theme::scheme(settings.theme));
        // The Launcher draws in the app's Light/Dark choice too.
        if let Some(launcher) = &s.settings.launcher {
            let choice = settings.theme;
            launcher.update(move |l, tx| crate::launcher::set_theme(l, choice, tx));
        }
    }
    let Some(engine) = &s.engine else { return };
    // Until the mounted Volumes are known, telling the Engine would drop them all from the Index.
    if let Some(mounted) = &s.reading.settings.mounted {
        let indexed: Vec<VolumeInfo> = mounted.iter().filter(|v| settings.is_indexed(v)).cloned().collect();
        engine.set_intervals(settings.intervals(&indexed));
        engine.set_volumes(mounted.clone(), indexed, settings.remotes.clone());
    }
    engine.set_duplicate_exclusions(settings.duplicate_exclusions.clone());
    engine.set_remote_names(&settings.remote_names);
    engine.perf.set_recording(settings.keep_in_tray);
}

/// Runs `work` off the UI thread, then `done` with its answer on it. Without a handle (a
/// headless run) both run at once.
fn later<T: Send + 'static>(
    s: &mut State,
    tx: &mut Tx,
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut State, T, &mut Tx) + Send + 'static,
) {
    let Some(handle) = s.settings.handle.clone() else {
        let answer = work();
        done(s, answer, tx);
        return;
    };
    let spawned = rune::task::spawn(name, move || {
        let answer = work();
        handle.update(move |s, tx| done(s, answer, tx));
    });
    if let Err(e) = spawned {
        s.settings.problem = Some(format!("Could not start {name}: {e}"));
    }
}

/// Grants (`on`) or revokes the Permission of `kind` on its subject through the Engine. Start at
/// login makes or removes its login entry off the UI thread (Windows waits for the elevation
/// prompt), and its switch moves once that is done. A failure leaves the Permission as it was
/// and says why.
fn set_permission(s: &mut State, kind: Kind, on: bool, tx: &mut Tx) {
    let Some(engine) = s.engine.clone() else { return };
    // Switching Live updates either way ends a login start's hold on them: the switch decides.
    if kind == Kind::LiveHelper {
        crate::host::end_live_hold(s);
    }
    let change = move || -> Result<(), String> {
        if !on {
            return engine.permissions().revoke(kind, kind.subject());
        }
        if kind == Kind::StartAtLogin {
            ve_ui_model::autostart::set(true)?;
        }
        engine.permissions().grant(kind, chrono::Utc::now().timestamp())?;
        if kind == Kind::LiveHelper {
            engine.set_live_helper(true);
        }
        Ok(())
    };
    if kind != Kind::StartAtLogin {
        let done = change();
        permission_changed(s, done, tx);
        return;
    }
    if std::mem::replace(&mut s.settings.login_busy, true) {
        return;
    }
    later(s, tx, "start at login", change, |s, done, tx| {
        s.settings.login_busy = false;
        permission_changed(s, done, tx);
    });
}

/// Saves what a grant, approval or revoke left, shows the Permissions as they are now, and says
/// why it failed, if it did.
fn permission_changed(s: &mut State, done: Result<(), String>, tx: &mut Tx) {
    if let Some(engine) = &s.engine {
        let now = chrono::Utc::now().timestamp();
        s.reading.settings.permissions = engine.permissions().list();
        s.reading.settings.asking = asking(engine, now);
    }
    commit(s, tx);
    if let Err(why) = done {
        s.settings.problem = Some(why);
    }
}

/// Checks the Settings' update switch each [`UPDATE_CHECK_EVERY`], and asks GitHub Releases once
/// a day is up since the last check.
fn watch_for_updates(handle: AppHandle<State>) {
    #[cfg(feature = "updater")]
    {
        let looking = handle.clone();
        let _ = rune::task::spawn("update checks", move || {
            loop {
                looking.update(|s, tx| {
                    let settings = &s.settings.settings;
                    let now = chrono::Utc::now().timestamp();
                    if settings.update_checks && ve_ui_model::update::due(settings.last_update_check, now) {
                        sections::check_for_updates(s, tx);
                    }
                });
                rune::task::sleep(UPDATE_CHECK_EVERY);
            }
        });
    }
    #[cfg(not(feature = "updater"))]
    let _ = (handle, UPDATE_CHECK_EVERY);
}

/// The `settings` scene: two Volumes (one a removable drive left out), a named Remote, an Offline
/// Location, an agent asking, and a Permission of each kind but resolver names.
pub fn scene(s: &mut State) {
    let now = s.reading.now;
    let volume = |mount: &str, identity: &str, label: &str, fs: &str, removable: bool| VolumeInfo {
        mount: mount.into(),
        identity: identity.into(),
        fs_type: fs.into(),
        label: label.into(),
        removable,
        network: false,
        read_only: false,
    };
    let nas = ve_core::Remote::new("me@nas", "/srv/backup").expect("a valid Remote");
    let mut settings = Settings::default();
    settings.add_remote(nas.clone(), 360);
    settings.set_remote_name(&nas, "NAS backups");
    let granted = |kind: Kind, subject: &str, module: Option<&str>| Permission {
        subject: subject.into(),
        module: module.map(Into::into),
        ..Permission::of(kind, Some(now - 86_400))
    };
    s.reading.settings = Reading {
        mounted: Some(vec![
            volume("/", "root-uuid", "/dev/nvme0n1p2", "ext4", false),
            volume("/run/media/me/USB", "usb-uuid", "USB", "exfat", true),
        ]),
        offline: vec![("old-uuid".into(), "/mnt/old-disk".into())],
        remote_synced: HashMap::from([(nas.identity(), Some(now - 3 * 3600))]),
        syncing: HashSet::from(["root-uuid".to_owned()]),
        permissions: vec![
            granted(Kind::LiveHelper, Kind::LiveHelper.subject(), None),
            granted(Kind::NetTrace, Kind::NetTrace.subject(), None),
            granted(Kind::ResolverMonitor, Kind::ResolverMonitor.subject(), None),
            granted(Kind::StartAtLogin, Kind::StartAtLogin.subject(), None),
            granted(Kind::Agent, "claude", Some("Files")),
            granted(Kind::AgentProposals, "claude", Some("Files")),
        ],
        asking: vec![Asking {
            code: "K7Q2".into(),
            agent: "cursor".into(),
            module: "Performance".into(),
            kind: Kind::Agent,
            what: "read Performance".into(),
            expires_at: now + 420,
        }],
    };
    s.settings = SettingsPage::new(settings, false, None);
    let shortcut = s.settings.settings.launcher_shortcut.clone();
    s.settings.shortcut_reported(ShortcutStatus::Active(shortcut));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn runtime(s: State, dark: bool) -> Runtime<State> {
        let mut rt = Runtime::new(
            s,
            crate::shell::view,
            theme::WINDOW,
            Env {
                system_dark: dark,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        rt
    }

    fn scene() -> State {
        let mut s = State::default();
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "settings").unwrap().1)(&mut s);
        s
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    #[test]
    fn a_stored_interval_that_is_not_a_choice_is_listed_before_manual() {
        assert_eq!(refresh_items(30), REFRESH_CHOICES);
        assert_eq!(refresh_items(45), [15, 30, 60, 120, 360, 45, 0]);
        assert_eq!(day_items(10), [1, 3, 7, 10, 14, 30, 60, 90]);
        assert_eq!(every_label(120), "2 h");
        assert_eq!(every_label(45), "45 min");
        assert_eq!(every_label(0), "Manual");
    }

    #[test]
    fn picking_an_interval_stores_it_for_that_volume_only() {
        let mut s = scene();
        let id = s.reading.settings.mounted.as_ref().unwrap()[0].identity.clone();
        let mut rt = runtime(s, false);
        click(&mut rt, &menu_key(&Menu::Volume(id.clone())));
        assert_eq!(rt.state.settings.menu, Some(Menu::Volume(id.clone())));
        // 2 h is the fourth choice.
        click(&mut rt, &format!("{}/menu/3", menu_key(&Menu::Volume(id.clone()))));
        s = rt.state;
        assert_eq!(s.settings.menu, None);
        assert_eq!(s.settings.settings.volume_refresh_minutes.get(&id), Some(&120));
        assert_eq!(s.settings.settings.refresh_minutes, Settings::default().refresh_minutes);
    }

    #[test]
    fn the_no_tray_note_stays_inside_the_background_card() {
        // #113: the note wraps under the switch, inside the card's padding.
        for dark in [false, true] {
            let mut s = scene();
            s.settings.has_tray = false;
            let rt = runtime(s, dark);
            let card = rt.presented("settings/background/card").expect("card drawn").0;
            let note = rt.presented("settings/background/no-tray").expect("note drawn").0;
            assert!(note[0] >= card[0] + theme::CARD_PAD - 0.5, "{note:?} in {card:?}");
            assert!(
                note[0] + note[2] <= card[0] + card[2] - theme::CARD_PAD + 0.5,
                "{note:?} in {card:?}"
            );
        }
    }

    /// The settings scene in a window with the window's keys, its shortcut field taking keys
    /// (as clicking it does) and an Entry in the Inspector.
    fn capturing() -> Runtime<State> {
        let spec = rune::AppSpec::new("settings", theme::WINDOW, State::default, crate::shell::view);
        let mut rt = rune::App::new(spec)
            .on_key_capture(crate::keys::capture)
            .init(|| {
                let mut s = scene();
                s.selection = Some(ve_engine::ui::Selection {
                    kind: "Entry",
                    id: "/a".into(),
                    name: "a".into(),
                });
                s.settings.shortcut.focused = true;
                s.settings.capturing = Some(s.settings.shortcut.text.clone());
                s
            })
            .headless_runtime(
                theme::WINDOW,
                Env {
                    system_dark: false,
                    scale: 1.0,
                },
            );
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<State>, key: rune::Key, mods: rune::Mods) {
        rt.key(rune::KeyEvent { key, mods });
        rt.frame(0.016);
    }

    #[test]
    fn esc_while_capturing_keeps_the_old_shortcut_and_the_inspector() {
        let mut rt = capturing();
        // A key no shortcut can use says so and keeps capturing.
        press(&mut rt, rune::Key::Text("k".into()), rune::Mods::default());
        assert!(
            rt.state
                .settings
                .shortcut_error
                .as_deref()
                .is_some_and(|e| e.contains("needs Ctrl")),
            "{:?}",
            rt.state.settings.shortcut_error
        );
        assert!(rt.state.settings.capturing.is_some());
        press(&mut rt, rune::Key::Escape, rune::Mods::default());
        let s = &rt.state;
        assert_eq!(s.settings.capturing, None);
        assert_eq!(s.settings.shortcut_error, None);
        assert_eq!(s.settings.shortcut.text, ve_ui_model::hotkey::DEFAULT);
        assert_eq!(s.settings.settings.launcher_shortcut, ve_ui_model::hotkey::DEFAULT);
        assert!(s.selection.is_some(), "Esc cancelled the capture, not the Inspector");
        // Not capturing now: Esc is the window's again.
        press(&mut rt, rune::Key::Escape, rune::Mods::default());
        assert_eq!(rt.state.selection, None);
    }

    #[test]
    fn a_pressed_chord_becomes_the_shortcut_even_a_page_key() {
        let mut rt = capturing();
        let ctrl = rune::Mods {
            ctrl: true,
            cmd: !cfg!(target_os = "macos"),
            ..rune::Mods::default()
        };
        press(&mut rt, rune::Key::Command('1'), ctrl);
        let s = &rt.state;
        assert_eq!(s.page, Page::Settings, "Ctrl+1 was captured, not Overview opened");
        assert_eq!(s.settings.settings.launcher_shortcut, "Ctrl+1");
        assert_eq!(s.settings.shortcut.text, "Ctrl+1");
        assert_eq!(s.settings.capturing, None);

        let mut rt = capturing();
        let mods = rune::Mods {
            alt: true,
            shift: true,
            ..rune::Mods::default()
        };
        press(&mut rt, rune::Key::Text("K".into()), mods);
        assert_eq!(rt.state.settings.settings.launcher_shortcut, "Alt+Shift+K");
        let mut rt = capturing();
        press(&mut rt, rune::Key::Function(5), rune::Mods::default());
        assert_eq!(rt.state.settings.settings.launcher_shortcut, "F5");
    }

    #[test]
    fn the_desktops_answer_is_shown() {
        let p = Palette::of(false);
        let held = |opened, by: Option<&str>| {
            ShortcutStatus::Refused(crate::launcher::Refusal::Held {
                trigger: "Alt+Space".into(),
                by: by.map(str::to_owned),
                settings_opened: opened,
            })
        };
        let says = |status: &ShortcutStatus| sections::launcher_status(status, "Ctrl+Alt+Space", &p).0;
        assert!(says(&ShortcutStatus::Pending).starts_with("Waiting for your desktop to approve Ctrl+Alt+Space"));
        assert_eq!(
            says(&ShortcutStatus::Active("Ctrl+Alt+Space".into())),
            "Ctrl+Alt+Space opens the Launcher from any app"
        );
        // Only a confirmed binding is said to work.
        let asked = says(&ShortcutStatus::Unconfirmed("Ctrl+Alt+Space".into()));
        assert!(asked.starts_with("Asked your desktop for Ctrl+Alt+Space") && !asked.contains("opens the Launcher"));
        assert!(
            says(&held(true, Some("KRunner"))).starts_with("KRunner already binds Alt+Space; your desktop's shortcut settings are open")
        );
        assert!(says(&held(false, None)).contains("free it in the desktop's shortcut settings"));
        assert!(says(&held(false, None)).contains("--launcher"));
        let kept = |opened| ShortcutStatus::InDesktop {
            asked: "Ctrl+Alt+K".into(),
            settings_opened: opened,
        };
        assert!(says(&kept(true)).contains("they are open to set Ctrl+Alt+K there"));
        assert!(says(&kept(false)).contains("Ctrl+Alt+K works once set in its shortcut settings"));
    }
}
