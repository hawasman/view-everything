//! Apps (#99): the installed programs (`apps.list`) with kind, version, install date and
//! On-disk Size from their Owner roots ("—" when none of their folders is indexed), and the
//! Startup tab (`apps.startup`): what starts at login and the file that defines it. Both on the
//! shared table; a row clicked shows the program or startup item in the Inspector.
//!
//! The Engine sizes programs under the Index's read lock: the lists are asked for off the UI
//! thread, every few seconds while the page shows (or until a first one is known, as the rail
//! shows Apps only then).

use std::borrow::Cow;
use std::cmp::Ordering;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use rune::{Cx, El, Tx, Waker, col, row};
use ve_engine::apps::{App, StartupItem, StartupKind};
use ve_engine::format::{count, size};
use ve_engine::ui::{Page, Selection};

use super::{PageDef, RailGroup};
use crate::commands;
use crate::controls;
use crate::state::State;
use crate::table::{self, Column, Rows, Sort, Table};
use crate::theme::{self, Palette};
use crate::widgets::{self, caption};

pub const PAGE: PageDef = PageDef {
    page: Page::Apps,
    title: "Apps",
    rail: None,
    group: Some(RailGroup::Performance),
    has_query: false,
    foot: false,
    shown: |s| s.apps.has_any(),
    view,
    lane: None,
    facts: Some(facts),
    inspector_body: None,
};

/// How often the lists are asked for again while the page shows, or until a first program or
/// startup item is known. The Engine answers with the same program list while the Index is
/// unchanged; startup items are a few small files read afresh each time.
const REFRESH: Duration = Duration::from_secs(5);

/// What stands in for a value no source gives or no Index folder holds.
const UNKNOWN: &str = "—";

/// The page's tabs, in order.
const TABS: [&str; 2] = ["Installed", "Startup"];

const fn column(title: &'static str, width: Option<f32>, end: bool, bar: bool) -> Column {
    Column { title, width, end, bar }
}

const INSTALLED: &[Column] = &[
    column("Name", None, false, false),
    column("Kind", Some(90.0), false, false),
    column("Version", Some(170.0), false, false),
    column("Installed", Some(140.0), false, false),
    column("On disk", Some(120.0), true, true),
];
const SIZE: usize = 4;

const STARTUP: &[Column] = &[
    column("Name", Some(190.0), false, false),
    column("Kind", Some(110.0), false, false),
    column("Scope", Some(70.0), false, false),
    column("Runs", None, false, false),
    column("Defined in", Some(240.0), false, false),
];

/// The page's state: the lists, their tables, the tab, and the fetch off the UI thread.
#[derive(Default)]
pub struct AppsState {
    /// Showing the Startup tab rather than Installed.
    pub startup_tab: bool,
    pub apps: Arc<Vec<App>>,
    pub startup: Arc<Vec<StartupItem>>,
    pub installed: Option<Table>,
    pub starts: Option<Table>,
    /// Whether a first answer arrived.
    pub loaded: bool,
    asked: Option<Instant>,
    fetching: bool,
}

impl AppsState {
    /// Whether any installed program or startup item is known: the rail shows Apps only then.
    pub fn has_any(&self) -> bool {
        !self.apps.is_empty() || !self.startup.is_empty()
    }

    /// Shows the lists; a table whose list did not change keeps everything.
    pub fn show(&mut self, apps: Arc<Vec<App>>, startup: Vec<StartupItem>) {
        self.loaded = true;
        if self.installed.is_none() || !Arc::ptr_eq(&self.apps, &apps) {
            self.apps = apps.clone();
            let rows = Arc::new(AppRows::new(apps));
            match &mut self.installed {
                Some(t) => t.set_rows(rows),
                None => {
                    let mut t = Table::new("apps/installed", INSTALLED, rows);
                    t.sort_by(Sort {
                        col: SIZE,
                        descending: true,
                    });
                    self.installed = Some(t);
                }
            }
        }
        if self.starts.is_none() || *self.startup != startup {
            let startup = Arc::new(startup);
            self.startup = startup.clone();
            let rows = Arc::new(StartupRows(startup));
            match &mut self.starts {
                Some(t) => t.set_rows(rows),
                None => {
                    let mut t = Table::new("apps/startup", STARTUP, rows);
                    t.sort_by(Sort { col: 0, descending: false });
                    self.starts = Some(t);
                }
            }
        }
    }
}

/// The Engine's last answer, waiting for the UI thread.
type Fetched = (Arc<Vec<App>>, Vec<StartupItem>);
static FETCHED: Mutex<Option<Fetched>> = Mutex::new(None);
static WAKER: OnceLock<Waker> = OnceLock::new();
/// Show in Browse's answer: the program's largest Owner root as an Entry, resolved off the UI
/// thread (it reads the Index).
static SHOWN: Mutex<Option<Result<(Page, Selection), String>>> = Mutex::new(None);

/// `AppSpec::setup` (through `hooks`): the waker the fetch calls.
pub fn setup(waker: Waker) {
    let _ = WAKER.set(waker);
}

/// `AppSpec::poll` (through `hooks`): asks the Engine for the lists off the UI thread while the
/// page shows or nothing is known yet, and shows its answer.
pub fn poll(s: &mut State) -> bool {
    let Some(engine) = s.engine.clone() else {
        return false;
    };
    let mut changed = false;
    if let Some(shown) = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).take() {
        match shown {
            Ok((page, selection)) => commands::show(s, page, selection),
            Err(e) => eprintln!("Show in Browse: {e}"),
        }
        changed = true;
    }
    let wanted = s.page == Page::Apps || !s.apps.has_any();
    let me = &mut s.apps;
    if let Some((apps, startup)) = FETCHED.lock().unwrap_or_else(|e| e.into_inner()).take() {
        me.fetching = false;
        me.show(apps, startup);
        changed = true;
    }
    if wanted && !me.fetching && me.asked.is_none_or(|at| at.elapsed() >= REFRESH) {
        me.asked = Some(Instant::now());
        me.fetching = true;
        let fetch = move || {
            let answer = (engine.apps_list(), engine.apps_startup());
            *FETCHED.lock().unwrap_or_else(|e| e.into_inner()) = Some(answer);
            if let Some(wake) = WAKER.get() {
                wake();
            }
        };
        if thread::Builder::new().name("ve-apps".into()).spawn(fetch).is_err() {
            me.fetching = false;
        }
    }
    changed
}

/// The program the Inspector shows, if any.
fn inspected(s: &State) -> Option<&App> {
    let sel = s.selection.as_ref().filter(|x| x.kind == "App")?;
    s.apps.apps.iter().find(|a| a.key() == sel.id)
}

/// Show in Browse: Browse with the program's largest Owner root in the Inspector, as rc.1.
fn show_in_browse(s: &mut State) {
    let (Some(engine), Some(root)) = (s.engine.clone(), inspected(s).and_then(|a| a.roots.first()).map(|r| r.0.clone())) else {
        return;
    };
    let moment = s.moment;
    let resolve = move || {
        let shown = commands::resolve(&engine, ve_engine::ui::Target::Entry(root), moment);
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(shown);
        if let Some(wake) = WAKER.get() {
            wake();
        }
    };
    let _ = thread::Builder::new().name("ve-apps-show".into()).spawn(resolve);
}

/// An install date in local time; "—" when the source gives none.
fn installed(secs: Option<i64>) -> String {
    match secs {
        Some(s) => ve_ui_model::format::time(s.saturating_mul(1_000_000_000)),
        None => UNKNOWN.to_owned(),
    }
}

fn on_disk(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| UNKNOWN.to_owned(), size)
}

/// Unknown values sort after known ones whichever the direction.
fn known_first<T: Ord>(a: Option<T>, b: Option<T>, descending: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) if descending => b.cmp(&a),
        (Some(a), Some(b)) => a.cmp(&b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

fn hashed(key: &str) -> u64 {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

/// The Installed tab's rows: row `id` is `apps[id]`.
struct AppRows {
    apps: Arc<Vec<App>>,
    largest: u64,
}

impl AppRows {
    fn new(apps: Arc<Vec<App>>) -> AppRows {
        let largest = apps.iter().filter_map(|a| a.size).max().unwrap_or(0);
        AppRows { apps, largest }
    }
}

impl Rows for AppRows {
    fn len(&self) -> usize {
        self.apps.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let program = &self.apps[id as usize].program;
        match col {
            0 => Cow::Borrowed(&program.name),
            1 => Cow::Borrowed(program.kind.name()),
            2 => Cow::Borrowed(program.version.as_deref().unwrap_or(UNKNOWN)),
            3 => Cow::Owned(installed(program.installed)),
            _ => Cow::Owned(on_disk(self.apps[id as usize].size)),
        }
    }

    fn bar(&self, id: u32) -> f32 {
        match self.apps[id as usize].size {
            Some(bytes) if self.largest > 0 => bytes as f32 / self.largest as f32,
            _ => 0.0,
        }
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let apps = &self.apps;
        let by_name = |a: &App, b: &App| {
            let lower = |x: &App| x.program.name.to_lowercase();
            lower(a).cmp(&lower(b)).then_with(|| a.key().cmp(&b.key()))
        };
        let flip = |o: Ordering| if descending { o.reverse() } else { o };
        let mut ids: Vec<u32> = (0..apps.len() as u32).collect();
        ids.sort_by(|&a, &b| {
            let (a, b) = (&apps[a as usize], &apps[b as usize]);
            match col {
                0 => flip(by_name(a, b)),
                1 => flip(a.program.kind.name().cmp(b.program.kind.name())).then_with(|| known_first(a.size, b.size, true)),
                2 => known_first(a.program.version.as_ref(), b.program.version.as_ref(), descending),
                3 => known_first(a.program.installed, b.program.installed, descending),
                _ => known_first(a.size, b.size, descending),
            }
            .then_with(|| by_name(a, b))
        });
        ids
    }

    fn inspect(&self, id: u32) -> Selection {
        let app = &self.apps[id as usize];
        Selection {
            kind: "App",
            id: app.key(),
            name: app.program.name.clone(),
        }
    }

    fn same(&self, id: u32) -> u64 {
        hashed(&self.apps[id as usize].key())
    }
}

/// The Startup tab's rows: row `id` is `items[id]`.
struct StartupRows(Arc<Vec<StartupItem>>);

impl Rows for StartupRows {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let item = &self.0[id as usize];
        match col {
            0 => Cow::Borrowed(&item.name),
            1 => Cow::Borrowed(item.kind.name()),
            2 => Cow::Borrowed(item.scope.name()),
            3 => Cow::Borrowed(item.command.as_deref().unwrap_or(UNKNOWN)),
            _ => item.source.to_string_lossy(),
        }
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let items = &self.0;
        let mut ids: Vec<u32> = (0..items.len() as u32).collect();
        ids.sort_by_cached_key(|&id| {
            let item = &items[id as usize];
            let lower = |s: &str| s.to_lowercase();
            let by = match col {
                0 => lower(&item.name),
                1 => lower(item.kind.name()),
                2 => lower(item.scope.name()),
                3 => lower(item.command.as_deref().unwrap_or("")),
                _ => item.source.to_string_lossy().into_owned(),
            };
            (by, lower(&item.name), item.key())
        });
        if descending {
            ids.reverse();
        }
        ids
    }

    fn inspect(&self, id: u32) -> Selection {
        let item = &self.0[id as usize];
        Selection {
            kind: "Startup item",
            id: item.key(),
            name: item.name.clone(),
        }
    }

    fn same(&self, id: u32) -> u64 {
        hashed(&self.0[id as usize].key())
    }
}

/// The Inspector's facts for the program or startup item it shows.
fn facts(s: &State) -> Vec<(String, String)> {
    let Some(sel) = &s.selection else {
        return Vec::new();
    };
    let fact = |label: &str, value: String| (label.to_owned(), value);
    match sel.kind {
        "App" => {
            let Some(app) = s.apps.apps.iter().find(|a| a.key() == sel.id) else {
                return Vec::new();
            };
            let program = &app.program;
            let mut facts = vec![
                fact("Kind", program.kind.name().to_owned()),
                fact("Source", format!("{} · {}", program.source, program.id)),
                fact("Version", program.version.clone().unwrap_or_else(|| UNKNOWN.to_owned())),
                fact("Installed", installed(program.installed)),
                fact("On disk", on_disk(app.size)),
            ];
            if app.roots.is_empty() {
                facts.push(fact("Owner roots", "None in the Index".to_owned()));
            }
            facts.extend(
                app.roots
                    .iter()
                    .map(|(path, bytes)| (format!("Owner root · {}", size(*bytes)), path.display().to_string())),
            );
            facts
        }
        "Startup item" => {
            let Some(item) = s.apps.startup.iter().find(|i| i.key() == sel.id) else {
                return Vec::new();
            };
            let mut facts = vec![
                fact("Kind", item.kind.name().to_owned()),
                fact("Runs", item.command.clone().unwrap_or_else(|| UNKNOWN.to_owned())),
                fact("Defined in", item.source.display().to_string()),
            ];
            facts.extend(item.drop_ins.iter().map(|p| fact("Drop-in", p.display().to_string())));
            facts.push(fact("Scope", item.scope.name().to_owned()));
            if !item.only_in.is_empty() {
                facts.push(fact("Only in", item.only_in.join(", ")));
            }
            if !item.not_in.is_empty() {
                facts.push(fact("Not in", item.not_in.join(", ")));
            }
            facts
        }
        _ => Vec::new(),
    }
}

/// The line under the title: what the tab lists.
fn summary(me: &AppsState) -> String {
    if me.startup_tab {
        let items = &me.startup;
        let units = items.iter().filter(|i| i.kind == StartupKind::Systemd).count();
        let counted = |n: usize, one: &str, many: &str| format!("{} {}", count(n as u64), if n == 1 { one } else { many });
        format!(
            "{} at login · {}, {}",
            counted(items.len(), "starts", "start"),
            counted(items.len() - units, "autostart entry", "autostart entries"),
            counted(units, "systemd user unit", "systemd user units")
        )
    } else {
        let sized: Vec<u64> = me.apps.iter().filter_map(|a| a.size).collect();
        format!(
            "{} installed · {} with folders in the Index, {} on disk",
            count(me.apps.len() as u64),
            count(sized.len() as u64),
            size(sized.iter().sum())
        )
    }
}

fn view(s: &State, _: &mut Cx<State>, p: &Palette) -> El {
    let me = &s.apps;
    let mut head = col()
        .key("apps/head")
        .w_full()
        .gap(theme::TIGHT)
        .child(widgets::page_title(PAGE.title, p));
    if me.has_any() {
        head = head.child(caption(&summary(me), p).key("apps/facts"));
    }
    let mut top = row()
        .key("apps/top")
        .w_full()
        .gap(theme::GAP)
        .items_start()
        .child(head.grow(1.0).min_w(0.0));
    if let Some(app) = inspected(s) {
        // rc.1's Inspector action, here beside the title until the Inspector takes actions.
        top = top.child(widgets::button(
            "apps/show-in-browse",
            "Show in Browse",
            widgets::Kind::Secondary,
            app.roots.is_empty(),
            p,
            |s: &mut State, _: &mut Tx| show_in_browse(s),
        ));
    }
    let page = col().key("page/apps").w_full().grow(1.0).min_h(0.0).gap(theme::GAP).child(top);
    if !me.has_any() {
        let why = if me.loaded {
            "No installed programs or startup items found"
        } else {
            "Reading installed programs…"
        };
        return page.child(caption(why, p).key("apps/empty"));
    }
    let tabs = controls::segmented(
        "apps/tab",
        &TABS,
        usize::from(me.startup_tab),
        p,
        |s: &mut State, i: usize, _: &mut Tx| s.apps.startup_tab = i == 1,
    );
    let page = page.child(row().w_full().child(tabs));
    let (len, none) = if me.startup_tab {
        (me.startup.len(), "Nothing starts at login")
    } else {
        (me.apps.len(), "No installed programs found")
    };
    if len == 0 {
        return page.child(caption(none, p).key("apps/none"));
    }
    let body = if me.startup_tab {
        table::view(s, |s| s.apps.starts.as_ref(), |s| s.apps.starts.as_mut(), p)
    } else {
        table::view(s, |s| s.apps.installed.as_ref(), |s| s.apps.installed.as_mut(), p)
    };
    page.child(col().w_full().grow(1.0).min_h(0.0).child(body))
}

/// The `apps` scene: a handful of programs, sized and not, and what starts at login.
pub fn scene(s: &mut State) {
    use std::path::PathBuf;
    use ve_core::{Owner, OwnerKind};
    use ve_engine::apps::{AppKind, Program, Scope};
    let now = s.reading.now;
    let mib = 1_048_576;
    let program = |name: &str, kind: AppKind, source: &'static str, version: Option<&str>, days: Option<i64>| Program {
        name: name.to_owned(),
        kind,
        source,
        id: name.to_lowercase().replace(' ', "-"),
        version: version.map(str::to_owned),
        installed: days.map(|d| now - d * 86_400),
        owner: Owner::new(OwnerKind::Program, name, source),
        launch: None,
    };
    let app = |program: Program, roots: &[(&str, u64)]| App {
        size: (!roots.is_empty()).then(|| roots.iter().map(|r| r.1).sum()),
        roots: roots.iter().map(|(p, b)| (PathBuf::from(p), *b)).collect(),
        program,
    };
    let apps = vec![
        app(
            program("Cyberpunk 2077", AppKind::Game, "Steam", None, Some(120)),
            &[("/home/user/.local/share/Steam/steamapps/common/Cyberpunk 2077", 71_200 * mib)],
        ),
        app(
            program("org.blender.Blender", AppKind::Flatpak, "Flatpak", Some("4.3.2"), Some(14)),
            &[("/var/lib/flatpak/app/org.blender.Blender", 1_420 * mib)],
        ),
        app(
            program("firefox", AppKind::Package, "pacman", Some("133.0-1"), Some(3)),
            &[("/usr/lib/firefox", 248 * mib)],
        ),
        app(
            program("rust", AppKind::Package, "pacman", Some("1:1.83.0-1"), Some(9)),
            &[("/usr/lib/rustlib", 1_050 * mib)],
        ),
        app(program("zstd", AppKind::Package, "pacman", Some("1.5.6-1"), None), &[]),
        app(
            program("resolve", AppKind::Program, "/opt", None, None),
            &[("/opt/resolve", 3_900 * mib)],
        ),
    ];
    let item = |name: &str, kind: StartupKind, id: &str, command: Option<&str>, source: &str| StartupItem {
        name: name.to_owned(),
        kind,
        id: id.to_owned(),
        command: command.map(str::to_owned),
        source: PathBuf::from(source),
        scope: Scope::User,
        only_in: Vec::new(),
        not_in: Vec::new(),
        drop_ins: Vec::new(),
    };
    let startup = vec![
        item(
            "Nextcloud",
            StartupKind::Autostart,
            "com.nextcloud.desktopclient.nextcloud.desktop",
            Some("nextcloud --background"),
            "/home/user/.config/autostart/com.nextcloud.desktopclient.nextcloud.desktop",
        ),
        item(
            "Syncthing",
            StartupKind::Systemd,
            "syncthing.service",
            Some("/usr/bin/syncthing serve --no-browser"),
            "/usr/lib/systemd/user/syncthing.service",
        ),
        item(
            "Backup timer",
            StartupKind::Systemd,
            "backup.timer",
            None,
            "/home/user/.config/systemd/user/backup.timer",
        ),
    ];
    s.apps.show(Arc::new(apps), startup);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hooks, keys, shell};
    use rune::{App as RuneApp, AppSpec, Env, Runtime};

    fn runtime(dark: bool) -> Runtime<State> {
        let spec = AppSpec {
            poll: Some(hooks::poll),
            ..AppSpec::new("apps", theme::WINDOW, State::default, shell::view)
        };
        let mut rt = RuneApp::new(spec)
            .on_key_capture(keys::capture)
            .init(|| {
                let mut s = State {
                    page: Page::Apps,
                    ..State::default()
                };
                scene(&mut s);
                s
            })
            .headless_runtime(
                theme::WINDOW,
                Env {
                    system_dark: dark,
                    scale: 1.0,
                },
            );
        for i in 0..100 {
            rt.frame(0.016 * f64::from(i));
            if rt.state.apps.installed.as_ref().is_some_and(|t| t.sort().is_some()) {
                break;
            }
        }
        rt.frame(2.0);
        rt
    }

    fn names(rows: &AppRows, col: usize, descending: bool) -> Vec<String> {
        rows.sorted(col, descending).iter().map(|&i| rows.cell(i, 0).into_owned()).collect()
    }

    #[test]
    fn programs_sort_by_size_with_the_unsized_last_both_ways() {
        let mut s = State::default();
        scene(&mut s);
        let rows = AppRows::new(s.apps.apps.clone());
        let largest = names(&rows, SIZE, true);
        assert_eq!(largest.first().map(String::as_str), Some("Cyberpunk 2077"));
        assert_eq!(largest.last().map(String::as_str), Some("zstd"));
        assert_eq!(names(&rows, SIZE, false).last().map(String::as_str), Some("zstd"));
        assert_eq!(names(&rows, 3, true)[4..], ["resolve", "zstd"]);
        assert_eq!(rows.cell(4, SIZE), UNKNOWN);
        assert!((rows.bar(0) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_installed_tab_lists_programs_largest_first_and_inspects_a_click() {
        for dark in [false, true] {
            let mut rt = runtime(dark);
            let tree = rt.a11y_json();
            for words in [
                "6 installed · 5 with folders in the Index",
                "On disk ↓",
                "Cyberpunk 2077",
                "Startup",
            ] {
                assert!(tree.contains(words), "{words} missing (dark={dark})");
            }
            rt.click("apps/installed/r0");
            rt.frame(2.1);
            let sel = rt.state.selection.clone().expect("a program in the Inspector");
            assert_eq!((sel.kind, sel.name.as_str()), ("App", "Cyberpunk 2077"));
            let facts = facts(&rt.state);
            assert!(facts.iter().any(|(l, v)| l == "Kind" && v == "Game"), "{facts:?}");
            assert!(facts.iter().any(|(l, _)| l.starts_with("Owner root")), "{facts:?}");
            rt.frame(2.2);
            assert!(rt.a11y_json().contains("Show in Browse"), "rc.1's Inspector action");
        }
    }

    #[test]
    fn the_startup_tab_lists_what_starts_at_login() {
        let mut rt = runtime(false);
        rt.click("apps/tab/Startup");
        rt.frame(2.1);
        for _ in 0..20 {
            rt.frame(2.2);
        }
        let tree = rt.a11y_json();
        assert!(
            tree.contains("3 start at login · 1 autostart entry, 2 systemd user units"),
            "{tree}"
        );
        assert!(tree.contains("Syncthing"));
        let t = rt.state.apps.starts.as_ref().unwrap();
        assert_eq!(t.sort(), Some(Sort { col: 0, descending: false }));
    }
}
