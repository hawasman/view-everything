//! The sections after Locations: Theme, Cleaner, Duplicates, Live updates, Background, Launcher
//! and Updates.

use rune::{El, Tx, col, el, row, text};
use ve_core::{Query, QueryContext};
use ve_engine::permissions::Kind as Permission;
use ve_ui_model::settings::{ThemeChoice, default_duplicate_exclusions};

use super::{EXCLUSIONS_DEBOUNCE, Menu, SettingsPage, commit, save, section, select, set_permission};
use crate::controls;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};

const THEMES: [(&str, ThemeChoice); 3] = [
    ("System", ThemeChoice::System),
    ("Light", ThemeChoice::Light),
    ("Dark", ThemeChoice::Dark),
];
/// The Launcher's shortcut field.
const SHORTCUT_W: f32 = 240.0;

/// A line of text in a card that wraps at the card's width.
fn wrapped(key: &str, words: &str, color: rune::Color) -> El {
    text(words).key(key).w_full().wrap().font(theme::SMALL).color(color)
}

/// A title in a card and the muted line under it.
fn label(title: &str, note: &str, p: &Palette) -> El {
    col()
        .grow(1.0)
        .min_w(0.0)
        .gap(theme::TIGHT)
        .child(text(title).font(theme::BODY_STRONG).color(p.text))
        .child(text(note).font(theme::SMALL).color(p.muted).w_full().wrap())
}

pub fn theme(s: &State, p: &Palette) -> El {
    let page = &s.settings;
    let chosen = THEMES.iter().position(|&(_, c)| c == page.settings.theme).unwrap_or(0);
    let labels = THEMES.map(|(l, _)| l);
    let showing = if p.dark { "Showing dark" } else { "Showing light" };
    let card = col()
        .w_full()
        .gap(theme::GAP)
        .child(
            row()
                .w_full()
                .center_y()
                .child(controls::segmented(
                    "settings/theme/choice",
                    &labels,
                    chosen,
                    p,
                    |s: &mut State, i, tx: &mut Tx| {
                        s.settings.settings.theme = THEMES[i].1;
                        commit(s, tx);
                    },
                ))
                .child(el().grow(1.0))
                .child(widgets::caption(showing, p)),
        )
        .child(
            row()
                .w_full()
                .gap(theme::GAP)
                .center_y()
                .child(controls::switch_row(
                    "settings/theme/reduce-motion",
                    "Reduce motion",
                    page.settings.reduce_motion,
                    false,
                    p,
                    |s: &mut State, on, tx: &mut Tx| {
                        s.settings.settings.reduce_motion = on;
                        commit(s, tx);
                    },
                ))
                .child(widgets::caption("Off follows the operating system.", p)),
        );
    section(
        "theme",
        "Theme",
        "System follows the operating system and changes with it. Reduce motion turns off the short transitions.",
        card,
        p,
    )
}

pub fn cleaner(page: &SettingsPage, p: &Palette) -> El {
    let line = |title: &str, note: &str, menu: Menu, days: u64| {
        row()
            .w_full()
            .gap(theme::GAP)
            .center_y()
            .child(label(title, note, p))
            .child(select(menu, title, days, page, p))
    };
    let card = col()
        .w_full()
        .gap(theme::GAP)
        .child(line(
            "Temporary files",
            "Pre-ticked when nothing in them changed for this long",
            Menu::TempDays,
            page.settings.cleaner_temp_days,
        ))
        .child(line(
            "Build artefacts",
            "Pre-ticked when nothing in the project changed for this long",
            Menu::BuildDays,
            page.settings.cleaner_build_days,
        ));
    section(
        "cleaner",
        "Cleaner",
        "The Cleaner pre-ticks only what has been left alone long enough. Caches and node_modules are never pre-ticked.",
        card,
        p,
    )
}

pub fn duplicates(page: &SettingsPage, p: &Palette) -> El {
    let field = controls::field(
        "settings/exclusions",
        "Duplicate Exclusions",
        &page.exclusions,
        "A Query, e.g. \"*/node_modules/*\"|\"*/.git/*\"",
        false,
        p,
        |s: &mut State| &mut s.settings.exclusions,
    )
    .on_input_change(exclusions_typed);
    let is_default = page.settings.duplicate_exclusions == default_duplicate_exclusions() && page.exclusions_error.is_none();
    let mut card = col()
        .w_full()
        .gap(theme::INNER)
        .child(text("Duplicate Exclusions").font(theme::BODY_STRONG).color(p.text))
        .child(wrapped(
            "settings/exclusions/about",
            "A Query for files a Duplicate search leaves out. A folder name such as \"target\" or \"vendor\" matches at any depth, anywhere in your files.",
            p.muted,
        ))
        .child(controls::field_box(field, p));
    if let Some(error) = &page.exclusions_error {
        card = card.child(wrapped("settings/exclusions/error", error, p.negative));
    }
    card = card.child(row().child(widgets::button(
        "settings/exclusions/reset",
        "Reset to default",
        Kind::Secondary,
        is_default,
        p,
        |s: &mut State, tx: &mut Tx| {
            let text = default_duplicate_exclusions();
            s.settings.exclusions.replace_text(text.clone());
            set_exclusions(s, text, tx);
        },
    )));
    section(
        "duplicates",
        "Duplicates",
        "Files this Query matches are left out of Duplicate searches, as if they did not exist. The default skips dependency, build, VCS and package-cache folders.",
        card,
        p,
    )
}

/// Typing in the Duplicate Exclusions: they are saved once typing pauses.
fn exclusions_typed(s: &mut State, tx: &mut Tx) {
    let page = &mut s.settings;
    page.exclusions_typed += 1;
    let (typed, text) = (page.exclusions_typed, page.exclusions.text.clone());
    let Some(handle) = page.handle.clone() else {
        return set_exclusions(s, text, tx);
    };
    let _ = rune::task::spawn_after("duplicate exclusions", EXCLUSIONS_DEBOUNCE, move || {
        handle.update(move |s, tx| {
            if s.settings.exclusions_typed == typed {
                set_exclusions(s, text, tx);
            }
        });
    });
}

/// Keeps the typed Duplicate Exclusions when they parse as a Query; otherwise says why not and
/// keeps the saved text, which the Engine goes on using.
fn set_exclusions(s: &mut State, text: String, tx: &mut Tx) {
    let page = &mut s.settings;
    let context = QueryContext::new(page.categories.clone(), chrono::Local::now());
    match Query::parse(&text, &context) {
        Ok(_) => {
            page.exclusions_error = None;
            if page.settings.duplicate_exclusions != text {
                page.settings.duplicate_exclusions = text;
                commit(s, tx);
            }
        }
        Err(e) => page.exclusions_error = Some(e.to_string()),
    }
}

/// The Linux section: the switch that starts the `fanotify` helper (ADR-0009).
pub fn live_updates(s: &State, p: &Palette) -> El {
    let on = s.reading.settings.permissions.iter().any(|g| g.kind == Permission::LiveHelper);
    let card = controls::switch_row(
        "settings/live",
        "Follow file changes live (asks for administrator authentication)",
        on,
        false,
        p,
        |s: &mut State, on, tx: &mut Tx| set_permission(s, Permission::LiveHelper, on, tx),
    );
    section(
        "live",
        "Live updates",
        "Without it, changes are found when a Volume is walked again. With it, they reach the Index within seconds. Asks for your password each time the app starts; the helper runs only while the app does and only reports which files changed.",
        card,
        p,
    )
}

/// The Background section: keep running in the tray, and start at login.
pub fn background(s: &State, p: &Palette) -> El {
    let page = &s.settings;
    let tray = page.has_tray;
    let login = s.reading.settings.permissions.iter().any(|g| g.kind == Permission::StartAtLogin);
    let mut card = col().w_full().gap(theme::GAP).child(controls::switch_row(
        "settings/background/tray",
        "Closing the window keeps the app in the tray",
        page.settings.keep_in_tray && tray,
        !tray,
        p,
        |s: &mut State, on, tx: &mut Tx| {
            s.settings.settings.keep_in_tray = on;
            commit(s, tx);
        },
    ));
    if !tray {
        // Its own line under the switch, wrapping inside the card (#113).
        card = card.child(wrapped(
            "settings/background/no-tray",
            "No system tray found (GNOME needs the AppIndicator extension)",
            p.muted,
        ));
    }
    card = card.child(controls::switch_row(
        "settings/background/login",
        "Start at login",
        login,
        page.login_busy,
        p,
        |s: &mut State, on, tx: &mut Tx| set_permission(s, Permission::StartAtLogin, on, tx),
    ));
    section(
        "background",
        "Background",
        "The app can keep running in the system tray after its window closes, so the Index stays fresh and Live updates keep running, and can start when you log in.",
        card,
        p,
    )
}

/// The Launcher section: its global shortcut, and what the desktop made of it.
pub fn launcher(page: &SettingsPage, p: &Palette) -> El {
    let field = controls::field(
        "settings/shortcut",
        "Launcher shortcut",
        &page.shortcut,
        ve_ui_model::hotkey::DEFAULT,
        false,
        p,
        |s: &mut State| &mut s.settings.shortcut,
    )
    .on_submit(|s: &mut State, tx: &mut Tx| apply_shortcut(s, true, tx))
    .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
        if !focused {
            apply_shortcut(s, false, tx);
        }
    });
    let line = match &page.shortcut_error {
        Some(error) => wrapped("settings/shortcut/status", error, p.negative),
        None => wrapped(
            "settings/shortcut/status",
            &launcher_status(&page.settings.launcher_shortcut),
            p.muted,
        ),
    };
    let card = col()
        .w_full()
        .gap(theme::INNER)
        .child(text("Shortcut").font(theme::BODY_STRONG).color(p.text))
        .child(wrapped(
            "settings/shortcut/about",
            "Modifiers and one key, e.g. Alt+Space or Ctrl+Shift+K. Enter applies it.",
            p.muted,
        ))
        .child(row().w(SHORTCUT_W).child(controls::field_box(field, p)))
        .child(line);
    section(
        "launcher",
        "Launcher",
        "A global shortcut opens the Launcher from any app, even with this window closed while the app stays in the tray: type part of a file or folder name, Enter opens it, Shift+Enter shows it in Browse. The tray menu opens it too.",
        card,
        p,
    )
}

/// Keeps the typed shortcut once it names one; otherwise says why not. Unchanged text does
/// nothing unless Enter asks again.
fn apply_shortcut(s: &mut State, enter: bool, tx: &mut Tx) {
    let page = &mut s.settings;
    let typed = page.shortcut.text.trim().to_owned();
    if typed == page.settings.launcher_shortcut && !enter {
        page.shortcut_error = None;
        return;
    }
    match ve_ui_model::hotkey::Keys::parse(&typed) {
        Ok(keys) => {
            let canonical = keys.to_string();
            page.shortcut_error = None;
            page.shortcut.replace_text(canonical.clone());
            if page.settings.launcher_shortcut != canonical {
                page.settings.launcher_shortcut = canonical.clone();
                commit(s, tx);
            }
            apply_launcher_shortcut(s, &canonical);
        }
        Err(e) => page.shortcut_error = Some(e),
    }
}

/// Registers `canonical` as the Launcher's global shortcut with the desktop. The one place
/// Settings calls into the Launcher: `crate::launcher::apply_shortcut` (#102), which keeps the
/// desktop's answer in State, is wired here when #102 and #103 are merged; until then the saved
/// shortcut applies the next time the app starts.
fn apply_launcher_shortcut(_: &mut State, _canonical: &str) {}

/// What the Launcher section says about the saved shortcut.
fn launcher_status(shortcut: &str) -> String {
    format!("{shortcut} opens the Launcher from any app; a change applies the next time the app starts")
}

/// The Updates section: the daily-check switch, Check now and what the last check found.
pub fn updates(page: &SettingsPage, p: &Palette) -> El {
    let status = if page.update_status.is_empty() {
        format!("Version {}", env!("CARGO_PKG_VERSION"))
    } else {
        page.update_status.clone()
    };
    let checking = page.update_status == CHECKING;
    let card = row()
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(controls::switch_row(
            "settings/updates/daily",
            "Check for updates once a day",
            page.settings.update_checks,
            false,
            p,
            |s: &mut State, on, tx: &mut Tx| {
                s.settings.settings.update_checks = on;
                commit(s, tx);
            },
        ))
        .child(el().grow(1.0))
        .child(widgets::caption(&status, p).key("settings/updates/status"))
        .child(widgets::button(
            "settings/updates/check",
            "Check now",
            Kind::Secondary,
            checking || !cfg!(feature = "updater"),
            p,
            |s: &mut State, tx: &mut Tx| check_for_updates(s, tx),
        ));
    section(
        "updates",
        "Updates",
        "Asks GitHub Releases for a newer version at most once a day. A failed check only shows here.",
        card,
        p,
    )
}

const CHECKING: &str = "Checking…";

/// Asks GitHub Releases for the latest version, off the UI thread, and shows what it found.
pub fn check_for_updates(s: &mut State, tx: &mut Tx) {
    #[cfg(feature = "updater")]
    {
        use ve_ui_model::update;
        if s.settings.update_status == CHECKING {
            return;
        }
        s.settings.update_status = CHECKING.to_owned();
        let url = update::latest_url();
        super::later(
            s,
            tx,
            "update check",
            move || update::check(&url, update::CURRENT),
            |s, found, _| {
                s.settings.update_status = match found {
                    Ok(Some(r)) => format!("Version {} is available", r.version),
                    Ok(None) => format!("Up to date ({})", update::CURRENT),
                    Err(e) => format!("Could not check for updates: {e}"),
                };
                // Only the check time changed: nothing for the Engine to apply.
                s.settings.settings.last_update_check = Some(chrono::Utc::now().timestamp());
                save(s);
            },
        );
    }
    #[cfg(not(feature = "updater"))]
    let _ = (s, tx);
}
