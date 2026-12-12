//! The Launcher (#102, from spike #85): a small borderless window over the Index and installed
//! programs, keyboard only. The global shortcut (Settings' `launcher_shortcut`), the
//! tray menu or `view-everything --launcher` (the engine socket's `launcher`) opens it from
//! anywhere, with or without the main window, and closes it when it is open.
//!
//! Typing lists Entries and installed programs whose names match (`launch.match`, off the UI thread); each
//! row shows its icon ([`icons`]). Up and Down choose, Enter opens an Entry with the system
//! handler or starts a program, Shift+Enter shows an Entry in Browse, Esc or clicking elsewhere
//! closes it. The text stays for the session: reopening continues where it was left.

mod icons;
mod shortcut;

pub use shortcut::{Refusal, Status as ShortcutStatus, bind as bind_shortcut, recheck as recheck_shortcut};

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rune::{
    Align, App, AppHandle, AppSpec, Cx, DisplayTarget, El, Image, ImageCache, Key, KeyEvent, Latest, OverlayPlacement, ScreenEdge,
    ScrollSpec, TextEdit, Tx, Waker, WindowOptions, WindowSpec, col, el, icon, row, text, text_input,
};
use ve_core::CategoryMap;
use ve_engine::Engine;
use ve_engine::launch::{Kind, Launch, Match, Start};
use ve_engine::ui::Target;
use ve_ui_model::settings::ThemeChoice;

use crate::commands;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets;

/// The window's title, which window lists and tools see; the window itself draws none.
pub const TITLE: &str = "View Everything Launcher";
/// The window's key, for `--window launcher` in a headless run.
pub const KEY: &str = "launcher";
const SIZE: (f32, f32) = (640.0, 440.0);
/// The field's band at the top.
const FIELD_H: f32 = theme::CONTROL_H + 2.0 * theme::GAP;
/// From the top of the screen to the window.
const TOP: f32 = 160.0;
/// A search waits this long for the next key, so typing runs one search per pause.
const DEBOUNCE: Duration = Duration::from_millis(40);
/// Row icons, square.
const ICON: f32 = theme::CHIP_H;
/// The scale icons are rasterised at: sharp on a 2x display, scaled down on a 1x one, so the
/// rows need not know the display before they ask.
const ICON_SCALE: f32 = 2.0;

/// One match and the icon it shows, found off the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub m: Match,
    pub icon: icons::Source,
}

/// What the list shows.
#[derive(Clone, Debug, Default, PartialEq)]
enum Found {
    /// No text typed.
    #[default]
    Nothing,
    Rows(Vec<Row>),
    /// The Engine could not answer (the Index is still loading).
    Failed(String),
}

pub struct Launcher {
    query: TextEdit,
    found: Found,
    /// The text `found` answers; Enter waits for the answer to the text in the field.
    found_for: String,
    selected: usize,
    /// Why the last Enter did nothing.
    note: Option<String>,
    /// Whether the window has held focus since it last opened: losing focus closes it only
    /// then. A freshly mapped X11 window reports a focus loss before it gains focus.
    had_focus: bool,
    theme: ThemeChoice,
    categories: Arc<CategoryMap>,
    /// `None` in a headless run and in tests.
    engine: Option<Arc<Engine>>,
    results: Latest<(String, Result<Vec<Row>, String>)>,
    /// programs' icons, rasterised off the UI thread; `None` until `setup` runs.
    icons: Option<ImageCache>,
    /// The icon each listed row asked `icons` for. Held here: the cache keeps an image only
    /// while a handle to it lives, and a row shows its glyph until the image is ready.
    images: Vec<Option<Image>>,
    /// An icon settled since the last frame (found or not), so the view runs again.
    icon_settled: Arc<AtomicBool>,
    me: Option<AppHandle<Launcher>>,
    main: Option<AppHandle<State>>,
}

impl Default for Launcher {
    fn default() -> Launcher {
        Launcher {
            query: TextEdit::new(""),
            found: Found::Nothing,
            found_for: String::new(),
            selected: 0,
            note: None,
            had_focus: false,
            theme: ThemeChoice::System,
            categories: Arc::new(CategoryMap::builtin()),
            engine: None,
            results: Latest::default().debounce(DEBOUNCE),
            icons: None,
            images: Vec::new(),
            icon_settled: Arc::default(),
            me: None,
            main: None,
        }
    }
}

/// The Launcher's window, hidden until something opens it. `main` is the main window's handle,
/// for Shift+Enter.
pub fn window(theme: ThemeChoice, categories: CategoryMap, engine: Option<Arc<Engine>>, main: AppHandle<State>) -> WindowSpec<Launcher> {
    let spec = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        scenes: SCENES,
        ..AppSpec::new(TITLE, SIZE, Launcher::default, view)
    };
    let app = App::new(spec).color_scheme(theme::scheme(theme));
    let me = app.handle();
    let categories = Arc::new(categories);
    let app = app
        .init(move || Launcher {
            theme,
            categories: categories.clone(),
            engine: engine.clone(),
            me: Some(me.clone()),
            main: Some(main.clone()),
            ..Launcher::default()
        })
        .on_focus(|s, focused, tx| {
            if focused {
                s.had_focus = true;
            } else if s.had_focus {
                close(s, tx);
            }
        });
    // Made hidden at launch, not `windowless`. Rune limitation: X11 activation of a window that
    // the same open creates is ignored (the request reaches it before it is mapped), so a
    // windowless Launcher would show without focus the first time on X11 (spike #85). Rune has
    // no keep-above for a Wayland toplevel: there the compositor raises the window it activates.
    let options = WindowOptions::default()
        .visible(false)
        .borderless(true)
        .always_on_top(true)
        .resizable(false)
        .min_size((0.0, 0.0));
    WindowSpec::from_app(KEY, app).options(options)
}

/// Opens the Launcher, or closes it when it is open: the tray's and the engine socket's way in.
pub fn toggle(launcher: &AppHandle<Launcher>) {
    launcher.update(toggle_here);
}

/// Draws the Launcher in the app's Light/Dark choice from now on, as Settings changes it.
pub fn set_theme(s: &mut Launcher, choice: ThemeChoice, tx: &mut Tx) {
    s.theme = choice;
    tx.set_color_scheme(theme::scheme(choice));
}

/// [`toggle`] on the UI thread; the global shortcut's handler.
fn toggle_here(s: &mut Launcher, tx: &mut Tx) {
    if s.me.as_ref().is_some_and(AppHandle::is_visible) {
        close(s, tx);
    } else {
        show(s, tx);
    }
}

/// Shows the Launcher near the top of the primary display with the last text selected, and
/// gives it the keyboard. An activation token (the portal's, a tray's, or one made for an X11
/// window) lets the desktop hand over focus; without one `open` raises and activates it.
fn show(s: &mut Launcher, tx: &mut Tx) {
    let Some(me) = s.me.clone() else { return };
    let token = tx.activation_token().map(str::to_owned).or_else(shortcut::x11_token);
    let end = s.query.text.len();
    s.query.set_selection(0, end);
    s.query.focused = true;
    s.had_focus = false;
    // The Index changed since the last open.
    search(s);
    me.place(
        DisplayTarget::Primary,
        OverlayPlacement::Edge {
            edge: ScreenEdge::Top,
            margin: TOP,
            align: Align::Center,
            inset: 0.0,
        },
    );
    match token {
        Some(token) => me.activate(token),
        None => me.open(),
    }
}

/// Hides the Launcher. The focus loss the hiding brings is then not a reason to close again.
fn close(s: &mut Launcher, tx: &mut Tx) {
    s.had_focus = false;
    s.note = None;
    tx.close_window();
}

fn setup(s: &mut Launcher, waker: Waker) {
    s.results.set_waker(waker.clone());
    let settled = s.icon_settled.clone();
    s.icons = Some(ImageCache::new(Arc::new(move || {
        settled.store(true, Ordering::Release);
        waker();
    })));
}

/// Takes a search's answer when one landed; draws again when an icon settled.
fn poll(s: &mut Launcher, _: f64, tx: &mut Tx) -> bool {
    let icons = s.icon_settled.swap(false, Ordering::AcqRel);
    let Some((text, answer)) = s.results.take() else {
        return icons;
    };
    s.found_for = text;
    s.found = match answer {
        Ok(rows) => Found::Rows(rows),
        Err(e) => Found::Failed(e),
    };
    s.selected = 0;
    tx.scroll_into_view(row_key(0));
    request_icons(s);
    true
}

/// Asks the icon cache for each listed program's own icon.
fn request_icons(s: &mut Launcher) {
    let Some(cache) = &s.icons else { return };
    s.images = rows(s)
        .iter()
        .map(|r| match &r.icon {
            icons::Source::Themed { name, .. } => Some(cache.themed_icon(&[name.as_str()], None, ICON, ICON_SCALE)),
            icons::Source::File { path, .. } => Some(cache.file(path, ICON, ICON_SCALE)),
            icons::Source::Glyph(_) => None,
        })
        .collect();
}

/// Asks the Engine for the text's matches, off the UI thread.
fn search(s: &mut Launcher) {
    s.note = None;
    let text = s.query.text.trim().to_owned();
    let Some(engine) = s.engine.clone().filter(|_| !text.is_empty()) else {
        s.results.cancel();
        s.found = Found::Nothing;
        s.selected = 0;
        s.images.clear();
        return;
    };
    let categories = s.categories.clone();
    s.results.request(text, move |text| {
        let rows = engine.launch_match(&text).map(|matches| {
            matches
                .into_iter()
                .map(|m| Row {
                    icon: icons::of(&m, &categories),
                    m,
                })
                .collect()
        });
        (text, rows)
    });
}

fn rows(s: &Launcher) -> &[Row] {
    match &s.found {
        Found::Rows(rows) => rows,
        _ => &[],
    }
}

fn row_key(ix: usize) -> String {
    format!("launcher/row/{ix}")
}

/// Moves the choice `by` rows; `false` when there is nothing to choose.
fn select_by(s: &mut Launcher, by: isize, tx: &mut Tx) -> bool {
    let n = rows(s).len();
    if n == 0 {
        return false;
    }
    s.selected = (s.selected as isize + by).clamp(0, n as isize - 1) as usize;
    tx.scroll_into_view(row_key(s.selected));
    true
}

/// Enter opens the chosen Entry with the system handler or starts the chosen program;
/// Shift+Enter (`in_browse`) shows an Entry in Browse in the main window. Either closes the
/// Launcher; a match that cannot be opened leaves a note.
fn act(s: &mut Launcher, in_browse: bool, tx: &mut Tx) {
    // The list is still the answer to earlier text: its rows are not what was typed for.
    if s.found_for != s.query.text.trim() {
        return;
    }
    let Some(found) = rows(s).get(s.selected).map(|r| r.m.clone()) else {
        return;
    };
    if let Some(launch) = &found.launch {
        if in_browse {
            s.note = Some(format!("{} is a program: Enter starts it", found.name));
            return;
        }
        match start(launch, tx) {
            Ok(()) => close(s, tx),
            Err(e) => s.note = Some(format!("Could not start {}: {e}", found.name)),
        }
        return;
    }
    if in_browse {
        show_in_browse(s, found.path);
        return close(s, tx);
    }
    if found.offline {
        s.note = Some(format!("{} is on an Offline Volume: plug it in to open it", found.name));
    } else if found.remote {
        s.note = Some(format!("{} is on a Remote: Shift+Enter shows it in Browse", found.name));
    } else {
        match tx.open_path(&found.path) {
            Ok(()) => close(s, tx),
            Err(e) => s.note = Some(format!("Could not open {}: {e}", found.name)),
        }
    }
}

/// Starts a program by its launch command, apart from this process: it keeps running when the
/// app quits.
fn start(launch: &Launch, tx: &mut Tx) -> Result<(), String> {
    match launch.start()? {
        Start::Open(url) => tx.open_url(&url).map_err(|e| e.to_string()),
        Start::Run { argv, dir } => {
            let mut command = std::process::Command::new(&argv[0]);
            command.args(&argv[1..]).stdin(std::process::Stdio::null());
            if let Some(dir) = dir {
                command.current_dir(dir);
            }
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
            let mut child = command.spawn().map_err(|e| e.to_string())?;
            // Reaped when it exits, so it never lingers as a zombie.
            std::thread::spawn(move || child.wait());
            Ok(())
        }
    }
}

/// Shows the Entry at `path` in Browse in the main window and brings that window up. The Entry
/// is found off the UI thread (a Sync can hold the Index's lock), at the window's Moment.
fn show_in_browse(s: &Launcher, path: PathBuf) {
    let (Some(main), Some(engine)) = (s.main.clone(), s.engine.clone()) else {
        return;
    };
    main.open();
    let window = main.clone();
    main.update(move |st, _| {
        let moment = st.moment;
        std::thread::spawn(move || match commands::resolve(&engine, Target::Entry(path), moment) {
            Ok((page, selection)) => window.update(move |st, _| commands::show(st, page, selection)),
            Err(e) => eprintln!("Launcher: cannot show the Entry in Browse: {e}"),
        });
    });
}

/// The Launcher's keys, ahead of the field: Esc, Up, Down, Enter and Shift+Enter.
fn on_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match ev.key {
        Key::Escape => close(s, tx),
        Key::Up => return select_by(s, -1, tx),
        Key::Down => return select_by(s, 1, tx),
        Key::Enter => act(s, ev.mods.shift, tx),
        _ => return false,
    }
    true
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The line shown instead of the list.
fn message(s: &Launcher) -> Option<String> {
    match &s.found {
        Found::Nothing => Some("Type part of a file, folder or program name".into()),
        Found::Failed(e) => Some(capitalized(e)),
        Found::Rows(rows) if rows.is_empty() => Some(format!("No Entry or program name holds “{}”", s.query.text.trim())),
        Found::Rows(_) => None,
    }
}

fn view(s: &Launcher, cx: &mut Cx<Launcher>) -> El {
    let p = Palette::of(theme::is_dark(s.theme, cx.system_dark()));
    let field = text_input(&s.query, theme::BODY)
        .key("launcher/query")
        .label("Open a file, folder or program by name")
        .single_line()
        .grow(1.0)
        .color(p.text)
        .placeholder("Open a file, folder or program by name", p.muted)
        .on_edit(|s: &mut Launcher| &mut s.query)
        .on_input_change(|s: &mut Launcher, _: &mut Tx| search(s))
        .on_input_key(on_key);
    let body = match message(s) {
        Some(words) => col()
            .key("launcher/message")
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(theme::PAD)
            .child(text(words).font(theme::BODY).color(p.muted)),
        None => col()
            .key("launcher/list")
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec::default())
            .children(rows(s).iter().enumerate().map(|(ix, r)| row_view(s, ix, r, &p))),
    };
    // Until the desktop confirms the shortcut, the hint says so instead of the keys (#164).
    let hint = match s.note.clone().or_else(shortcut::hint) {
        Some(note) => text(note).font(theme::SMALL).color(p.warning).truncate(),
        None => widgets::caption("Enter opens or starts · Shift+Enter shows in Browse · Esc closes", &p),
    };
    col()
        .key("launcher")
        .w_full()
        .h_full()
        .radius(theme::RADIUS_CARD)
        .fill(p.surface)
        .border(1.0, p.border)
        .clip_rounded(theme::RADIUS_CARD)
        .child(
            row()
                .key("launcher/field")
                .w_full()
                .h(FIELD_H)
                .px(theme::GAP)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
                .child(field),
        )
        .child(body)
        .child(
            row()
                .key("launcher/hint")
                .w_full()
                .h(theme::STRIP_H)
                .px(theme::GAP)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], p.border)
                .child(hint),
        )
}

fn row_view(s: &Launcher, ix: usize, r: &Row, p: &Palette) -> El {
    let m = &r.m;
    let (detail, kind) = match &m.launch {
        Some(Launch::DesktopEntry(path)) => (path.display().to_string(), "Program"),
        Some(Launch::Flatpak(id)) => (format!("Flatpak {id}"), "Flatpak"),
        Some(Launch::Steam(id)) => (format!("Steam app {id}"), "Game"),
        None => (
            m.path.parent().map(|f| f.display().to_string()).unwrap_or_default(),
            if m.kind == Kind::Folder { "Folder" } else { "File" },
        ),
    };
    let mut line = row()
        .key(row_key(ix))
        .role("option")
        .label(m.name.as_str())
        .w_full()
        .h(theme::ROW_H)
        .px(theme::GAP)
        .gap(theme::GAP)
        .center_y()
        .hover(p.raised)
        .on_press(move |s: &mut Launcher, tx: &mut Tx| {
            s.selected = ix;
            act(s, false, tx);
        })
        .child(icon_view(s, ix, &r.icon, p))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(theme::TIGHT)
                .child(
                    text(m.name.as_str())
                        .font(theme::BODY)
                        .color(if m.offline { p.muted } else { p.text })
                        .truncate(),
                )
                .child(text(detail).font(theme::SMALL).color(p.muted).truncate()),
        );
    if ix == s.selected {
        line = line.fill(p.active);
    }
    // Warning ink, as the Offline tag: the Entry cannot be opened until its Volume is back.
    if m.offline {
        line = line.child(
            row()
                .h(theme::CHIP_H)
                .px(theme::INNER)
                .center_y()
                .radius(theme::RADIUS_CHIP)
                .fill(p.raised)
                .child(text("Offline").font(theme::SMALL).color(p.warning)),
        );
    }
    if m.remote {
        line = line.child(widgets::tag(&format!("launcher/row/{ix}/remote"), "Remote", p));
    }
    line.child(widgets::tag(&format!("launcher/row/{ix}/kind"), kind, p))
}

/// A row's icon: a program's own from the icon theme or its file, else a glyph in muted ink.
/// The glyph also stands in while a program's icon is still being read.
fn icon_view(s: &Launcher, ix: usize, source: &icons::Source, p: &Palette) -> El {
    let fallback = match source {
        icons::Source::Glyph(g) => *g,
        icons::Source::Themed { fallback, .. } | icons::Source::File { fallback, .. } => *fallback,
    };
    match s.images.get(ix).and_then(Option::as_ref) {
        Some(image) if image.is_ready() && image.error().is_none() => el().size(ICON, ICON).pixels(image.pixels()),
        _ => icon(icons::glyph(fallback), ICON).color(p.muted),
    }
}

/// A headless scene: its `--scene` name and how it sets the Launcher up.
type Scene = (&'static str, fn(&mut Launcher));

/// The headless scenes (`--window launcher --scene NAME`): the Launcher with fixed matches.
const SCENES: &[Scene] = &[("launcher", scene_matches), ("launcher-empty", |_| {})];

fn scene_matches(s: &mut Launcher) {
    let entry = |kind, name: &str, folder: &str| Match {
        kind,
        name: name.into(),
        path: PathBuf::from(folder).join(name),
        offline: false,
        remote: false,
        launch: None,
    };
    let program = Match {
        launch: Some(Launch::Flatpak("org.example.Reports".into())),
        ..entry(Kind::Program, "Reports", "")
    };
    let offline = Match {
        offline: true,
        ..entry(Kind::File, "report-2019.xlsx", "/run/media/me/Backup/Work")
    };
    let matches = [
        program,
        entry(Kind::Folder, "reports", "/home/me/Documents"),
        entry(Kind::File, "report.pdf", "/home/me/Documents/reports"),
        entry(Kind::File, "report-draft.md", "/home/me/Projects/site"),
        entry(Kind::File, "report_scan.png", "/home/me/Pictures"),
        entry(Kind::File, "report-call.mp3", "/home/me/Music"),
        entry(Kind::File, "reports.tar.gz", "/home/me/Downloads"),
        offline,
    ];
    s.query.replace_text("report");
    s.found_for = "report".into();
    s.found = Found::Rows(
        matches
            .into_iter()
            .map(|m| Row {
                icon: icons::of(&m, &s.categories),
                m,
            })
            .collect(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime, Shell};

    fn launcher(scene: fn(&mut Launcher)) -> Runtime<Launcher> {
        let mut state = Launcher::default();
        scene(&mut state);
        state.query.focused = true;
        let mut rt = Runtime::new(state, view, SIZE, Env::default());
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<Launcher>, key: Key, shift: bool) {
        rt.key(KeyEvent {
            key,
            mods: Mods { shift, ..Mods::default() },
        });
        rt.frame(0.1);
    }

    #[test]
    fn esc_closes_the_launcher() {
        let mut rt = launcher(|_| {});
        press(&mut rt, Key::Text("rep".into()), false);
        assert_eq!(rt.state.query.text, "rep");
        assert_eq!(rt.take_shell_request(), None);
        press(&mut rt, Key::Escape, false);
        assert_eq!(rt.take_shell_request(), Some(Shell::Close));
    }

    #[test]
    fn up_and_down_choose_a_row_within_the_list() {
        let mut rt = launcher(scene_matches);
        let n = rows(&rt.state).len();
        press(&mut rt, Key::Up, false);
        assert_eq!(rt.state.selected, 0);
        press(&mut rt, Key::Down, false);
        press(&mut rt, Key::Down, false);
        assert_eq!(rt.state.selected, 2);
        for _ in 0..n {
            press(&mut rt, Key::Down, false);
        }
        assert_eq!(rt.state.selected, n - 1);
    }

    #[test]
    fn enter_on_an_offline_entry_and_shift_enter_on_a_program_leave_a_note_and_stay_open() {
        let mut rt = launcher(scene_matches);
        let last = rows(&rt.state).len() - 1;
        for _ in 0..last {
            press(&mut rt, Key::Down, false);
        }
        press(&mut rt, Key::Enter, false);
        assert_eq!(
            rt.state.note.as_deref(),
            Some("report-2019.xlsx is on an Offline Volume: plug it in to open it")
        );
        assert_eq!(rt.take_shell_request(), None);

        let mut rt = launcher(scene_matches);
        press(&mut rt, Key::Enter, true);
        assert_eq!(rt.state.note.as_deref(), Some("Reports is a program: Enter starts it"));
        assert_eq!(rt.take_shell_request(), None);
    }

    #[test]
    fn enter_does_nothing_while_the_list_answers_earlier_text() {
        // The offline row is chosen: Enter on it would leave a note, if the list were current.
        let mut rt = launcher(|s| {
            scene_matches(s);
            s.selected = rows(s).len() - 1;
            s.query.replace_text("reportx");
        });
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.note, None);
        assert_eq!(rt.take_shell_request(), None);
        rt.state.found_for = "reportx".into();
        press(&mut rt, Key::Enter, false);
        assert!(rt.state.note.is_some());
    }

    #[test]
    fn the_message_says_what_to_type_and_what_found_nothing() {
        let mut s = Launcher::default();
        assert_eq!(message(&s).as_deref(), Some("Type part of a file, folder or program name"));
        s.query.replace_text("zz");
        s.found = Found::Rows(Vec::new());
        assert_eq!(message(&s).as_deref(), Some("No Entry or program name holds “zz”"));
        s.found = Found::Failed("the Index is still loading".into());
        assert_eq!(message(&s).as_deref(), Some("The Index is still loading"));
    }
}
