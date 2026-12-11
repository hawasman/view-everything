//! Duplicates (#95, #96): pairs of folders that share copies of the same files first ("photos and
//! backup share 4.2 GB"), then single files, by wasted space, on the shared table. The Query
//! filters them (a group shows whole when any copy counts). Picking a row shows it in the
//! Inspector and, under the table, its sides: keep one, Open or Show in Browse each, and Trash
//! others through the shared Trash confirmation. Hidden folders stay out (they are in the default
//! Duplicate Exclusions) until "Show hidden" is on. What it shows is read off the UI thread
//! ([`model`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::{Cx, El, PointerPress, ScrollSpec, Tx, col, row, text};
use ve_core::EntryId;
use ve_engine::format::{count, counted, size};
use ve_engine::ui::Page;

use super::{PageDef, RailGroup};
use crate::controls;
use crate::state::State;
use crate::table::{self, Hooks, Sort, Table};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind as Button, caption};

mod model;

pub use model::start;
use model::{DupRows, Look, Row};

pub const PAGE: PageDef = PageDef {
    page: Page::Duplicates,
    title: "Duplicates",
    rail: None,
    group: Some(RailGroup::Files),
    has_query: true,
    foot: false,
    shown: super::always,
    view,
    lane: None,
    facts: Some(facts),
    inspector_body: Some(inspector_body),
};

/// The table's key; its rows' memos start with it.
const TABLE: &str = "duplicates/list";
/// The most the chosen row's sides take under the table before they scroll.
const SIDES_MAX_H: f32 = 220.0;

/// The Duplicates' part of the window's state.
#[derive(Default)]
pub struct DuplicatesState {
    look: Arc<Look>,
    rows: Option<Arc<DupRows>>,
    pub table: Option<Table>,
    /// The side to keep per row (by `Row::key`); unset keeps `Row::original`.
    keep: HashMap<u64, usize>,
    /// Hidden folders are searched too.
    show_hidden: bool,
    /// The Duplicate Exclusions last handed to the Engine.
    pushed: Option<String>,
    /// Whether the page is shown: the reader asks for a search only then.
    pub active: Arc<AtomicBool>,
}

impl DuplicatesState {
    /// The row the cursor is on, while it is selected.
    fn chosen(&self) -> Option<&Row> {
        let (table, rows) = (self.table.as_ref()?, self.rows.as_ref()?);
        let id = table.cursor_id().filter(|&id| table.selected_ids().any(|s| s == id))?;
        Some(rows.get(id))
    }

    /// The side kept of `row`.
    fn kept(&self, row: &Row) -> usize {
        self.keep
            .get(&row.key)
            .copied()
            .filter(|&k| k < row.sides.len())
            .unwrap_or_else(|| row.original())
    }
}

/// A new [`Look`] from the reader, on the UI thread: new rows keep the sort, selection and cursor
/// of the rows that are the same.
fn take(s: &mut State, look: Look, tx: &mut Tx) {
    let st = &mut s.duplicates;
    let fresh = !Arc::ptr_eq(&look.rows, &st.look.rows);
    st.look = Arc::new(look);
    if !fresh && st.table.is_some() {
        return;
    }
    let rows = Arc::new(DupRows::new(st.look.rows.clone()));
    st.rows = Some(rows.clone());
    let present: std::collections::HashSet<u64> = st.look.rows.iter().map(|r| r.key).collect();
    st.keep.retain(|k, _| present.contains(k));
    match &mut st.table {
        Some(t) => t.set_rows(rows),
        None => st.table = Some(new_table(rows)),
    }
    // The chosen row may have gone (its copies trashed): the Inspector lets go of it.
    if s.page == Page::Duplicates && s.duplicates.chosen().is_none() && s.selection.as_ref().is_some_and(|x| x.kind == "Duplicates") {
        s.selection = None;
    }
    tx.invalidate_memos_by_prefix(format!("{TABLE}/"));
}

fn new_table(rows: Arc<DupRows>) -> Table {
    let mut t = Table::new(TABLE, model::COLUMNS, rows).with_hooks(Hooks {
        secondary: Some(menu),
        activate: Some(open_kept),
        toggle: None,
    });
    t.sort_by(Sort {
        col: model::WASTED,
        descending: true,
    });
    t
}

/// At the start of every frame (through `hooks`): tells the reader whether the page shows, and
/// hands the Engine the Duplicate Exclusions Settings holds, without hidden folders while "Show
/// hidden" is on. Never the Index.
pub fn poll(s: &mut State) {
    s.duplicates.active.store(s.page == Page::Duplicates, Ordering::Relaxed);
    let Some(engine) = &s.engine else { return };
    let text = &s.settings.settings.duplicate_exclusions;
    let wanted = if s.duplicates.show_hidden {
        ve_ui_model::settings::exclusions_showing_hidden(text)
    } else {
        text.clone()
    };
    if s.duplicates.pushed.as_ref() != Some(&wanted) {
        engine.set_duplicate_exclusions(wanted.clone());
        s.duplicates.pushed = Some(wanted);
    }
}

/// A right-click on a row: the shared Entry menu over every copy it covers.
fn menu(s: &mut State, id: u32, at: PointerPress, _: &mut Tx) {
    let Some(rows) = &s.duplicates.rows else { return };
    let ids: Vec<EntryId> = rows.get(id).sides.iter().flat_map(|x| x.copies.iter().map(|&(id, _)| id)).collect();
    if let Some(&last) = ids.first() {
        crate::actions::open_menu(s, ids, last, at);
    }
}

/// A double-click or Enter on a row: opens what it keeps.
fn open_kept(s: &mut State, id: u32, tx: &mut Tx) {
    let Some(rows) = &s.duplicates.rows else { return };
    let row = rows.get(id);
    let path = row.sides[s.duplicates.kept(row)].path.clone();
    open(s, &path, tx);
}

fn open(s: &mut State, path: &std::path::Path, tx: &mut Tx) {
    if let Err(e) = tx.open_path(path) {
        crate::actions::say(s, format!("Could not open {}: {e}", path.display()));
    }
}

/// The Inspector's facts for the chosen row.
fn facts(s: &State) -> Vec<(String, String)> {
    let st = &s.duplicates;
    let Some(r) = st.chosen() else { return Vec::new() };
    let mut facts = vec![
        (
            "Duplicates".to_owned(),
            if r.folders {
                format!(
                    "{} shared by the two folders, {} Duplicates",
                    counted(r.files as u64, "file"),
                    count(r.copies as u64)
                )
            } else {
                format!(
                    "{} Duplicates of {}",
                    count(r.copies as u64),
                    size(r.wasted / (r.copies as u64 - 1).max(1))
                )
            },
        ),
        (if r.folders { "Shared" } else { "Wasted" }.to_owned(), size(r.wasted)),
        ("Keep".to_owned(), r.sides[st.kept(r)].path.display().to_string()),
    ];
    let others = r.others(st.kept(r)).len();
    facts.push(("Trash others".to_owned(), duplicates_counted(others)));
    facts
}

fn view(s: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    let st = &s.duplicates;
    let mut page = col()
        .key("page/duplicates")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(theme::GAP)
        .child(widgets::page_title(PAGE.title, p))
        .child(
            text("Local files of 1 MB or more with the same content. Folders that share Duplicates come first, then single files, by wasted space. The Query filters them; Duplicate Exclusions are in Settings.")
                .key("duplicates/about")
                .w_full()
                .wrap()
                .font(theme::SMALL)
                .color(p.muted),
        )
        .child(search_bar(s, p));
    if let Some(e) = &st.look.exclusion_error {
        page = page.child(
            text(format!("The Duplicate Exclusions were ignored: {e}"))
                .key("duplicates/exclusion-error")
                .w_full()
                .wrap()
                .font(theme::BODY)
                .color(p.warning),
        );
    }
    if let Some(note) = crate::actions::note(s, p) {
        page = page.child(note);
    }
    let empty = st.table.as_ref().is_none_or(|t| t.len() == 0);
    let query = s.query.text.trim();
    if empty && st.look.searched && !st.look.hashing && !query.is_empty() {
        // The list follows the Query, as rc.1's did: say the Query is what hides them, and offer the
        // way back (#152).
        page = page.child(
            row()
                .key("duplicates/empty")
                .w_full()
                .gap(theme::GAP)
                .center_y()
                .child(
                    text(format!("No Duplicates match the Query “{query}”."))
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap()
                        .font(theme::BODY)
                        .color(p.muted),
                )
                .child(widgets::button(
                    "duplicates/clear-query",
                    "Clear Query",
                    Button::Secondary,
                    false,
                    p,
                    |s: &mut State, _: &mut Tx| {
                        let _ = crate::commands::run(s, ve_engine::ui::Command::Query(String::new()));
                    },
                )),
        );
    } else if empty {
        let words = if st.look.hashing || !st.look.searched {
            "No Duplicates found yet."
        } else {
            "No Duplicates among local files of 1 MB or more."
        };
        page = page.child(text(words).key("duplicates/empty").font(theme::BODY).color(p.muted));
    } else {
        page = page.child(table::view(s, |s| s.duplicates.table.as_ref(), |s| s.duplicates.table.as_mut(), p));
        if let Some(r) = st.chosen() {
            page = page.child(sides(st, r, s.engine.is_none(), p));
        }
    }
    for overlay in crate::actions::view(s, cx, p) {
        page = page.child(overlay);
    }
    page
}

/// The facts line or the search's progress, Show hidden and Rescan.
fn search_bar(s: &State, p: &Palette) -> El {
    let look = &s.duplicates.look;
    let status = if look.hashing {
        match look.progress {
            _ if look.paused => ve_engine::tasks::PAUSED.to_owned(),
            Some((stage, done, total)) if total > 0 => {
                let what = if stage == 2 {
                    "files hashed whole"
                } else {
                    "file starts and ends compared"
                };
                format!("Looking for Duplicates… {} of {} {what}", count(done), count(total))
            }
            _ => "Grouping files by size…".to_owned(),
        }
    } else {
        let wasted: u64 = look.rows.iter().map(|r| r.wasted).sum();
        let pairs = look.rows.iter().filter(|r| r.folders).count();
        let files = look.rows.len() - pairs;
        let mut line = format!(
            "{}, {} · {} wasted",
            counted(pairs as u64, "folder pair"),
            counted(files as u64, "file"),
            size(wasted)
        );
        if look.skipped > 0 {
            line += &format!(" · {} skipped by Duplicate Exclusions", counted(look.skipped, "file"));
        }
        line
    };
    row()
        .key("duplicates/search")
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(
            text(status)
                .key("duplicates/search/status")
                .font(theme::BODY)
                .color(p.muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(controls::switch_row(
            "duplicates/show-hidden",
            "Show hidden",
            s.duplicates.show_hidden,
            false,
            p,
            |s: &mut State, on, _: &mut Tx| s.duplicates.show_hidden = on,
        ))
        .child(widgets::button(
            "duplicates/rescan",
            "Rescan",
            Button::Secondary,
            (look.hashing && !look.paused) || s.engine.is_none(),
            p,
            |s: &mut State, _: &mut Tx| {
                if let Some(engine) = &s.engine {
                    ve_engine::start_hashing(&engine.shared);
                }
            },
        ))
}

/// The Inspector's part for the chosen row: Keep one of its sides, then Trash others.
fn inspector_body(s: &State, p: &Palette) -> El {
    let st = &s.duplicates;
    let Some(r) = st.chosen() else { return rune::el() };
    let kept = st.kept(r);
    let mut part = col()
        .key("inspector/keep")
        .w_full()
        .gap(theme::INNER)
        .child(caption(if r.folders { "Keep one folder" } else { "Keep one copy" }, p));
    for (i, side) in r.sides.iter().enumerate() {
        let is_kept = i == kept;
        let key = r.key;
        part = part.child(
            row()
                .key(format!("inspector/keep/{i}"))
                .w_full()
                .gap(theme::INNER)
                .center_y()
                .child(widgets::button(
                    &format!("inspector/keep/{i}/keep"),
                    if is_kept { "Kept" } else { "Keep" },
                    Button::Secondary,
                    is_kept,
                    p,
                    move |s: &mut State, _: &mut Tx| {
                        s.duplicates.keep.insert(key, i);
                    },
                ))
                .child(
                    text(side.path.display().to_string())
                        .font(theme::SMALL)
                        .color(if is_kept { p.text } else { p.muted })
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                ),
        );
    }
    let others = r.others(kept);
    part.child(widgets::button(
        "inspector/keep/trash-others",
        &format!("Trash others ({})", duplicates_counted(others.len())),
        Button::Secondary,
        s.engine.is_none() || others.is_empty(),
        p,
        move |s: &mut State, _: &mut Tx| crate::actions::ask_trash(s, others.clone()),
    ))
}

/// "1 Duplicate", "4 Duplicates".
fn duplicates_counted(n: usize) -> String {
    if n == 1 {
        "1 Duplicate".to_owned()
    } else {
        format!("{} Duplicates", count(n as u64))
    }
}

/// The chosen row's sides: keep one, Open and Show in Browse each; then Trash others.
fn sides(st: &DuplicatesState, r: &Row, headless: bool, p: &Palette) -> El {
    let kept = st.kept(r);
    let mut list = col()
        .key("duplicates/sides/list")
        .w_full()
        .gap(theme::INNER)
        .max_h(SIDES_MAX_H)
        .scroll(ScrollSpec::default());
    for (i, side) in r.sides.iter().enumerate() {
        let is_kept = i == kept;
        let what = if r.folders {
            format!("{} · {}", side.path.display(), duplicates_counted(side.copies.len()))
        } else {
            side.path.display().to_string()
        };
        let key = r.key;
        let path = side.path.clone();
        let shown = side.copies[0].1.clone();
        list = list.child(
            row()
                .key(format!("duplicates/side/{i}"))
                .w_full()
                .gap(theme::INNER)
                .center_y()
                .child(widgets::button(
                    &format!("duplicates/side/{i}/keep"),
                    if is_kept { "Kept" } else { "Keep" },
                    Button::Secondary,
                    is_kept,
                    p,
                    move |s: &mut State, _: &mut Tx| {
                        s.duplicates.keep.insert(key, i);
                    },
                ))
                .child(
                    text(what)
                        .font(theme::BODY)
                        .color(if is_kept { p.text } else { p.muted })
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(widgets::button(
                    &format!("duplicates/side/{i}/open"),
                    "Open",
                    Button::Ghost,
                    false,
                    p,
                    move |s: &mut State, tx: &mut Tx| open(s, &path, tx),
                ))
                .child(widgets::button(
                    &format!("duplicates/side/{i}/show"),
                    "Show in Browse",
                    Button::Ghost,
                    headless,
                    p,
                    move |s: &mut State, _: &mut Tx| crate::actions::show_in_browse(s, shown.clone()),
                )),
        );
    }
    let others = r.others(kept);
    let trash_words = format!("Trash others ({})", duplicates_counted(others.len()));
    col()
        .key("duplicates/sides")
        .w_full()
        .padding(theme::CARD_PAD)
        .gap(theme::GAP)
        .radius(theme::RADIUS_CARD)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(
            row()
                .key("duplicates/sides/head")
                .w_full()
                .gap(theme::GAP)
                .center_y()
                .child(
                    text(if r.folders {
                        format!("Keep one folder: the other's Duplicates of the {} files go", count(r.files as u64))
                    } else {
                        "Keep one: the other Duplicates go".to_owned()
                    })
                    .font(theme::BODY_STRONG)
                    .color(p.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
                )
                .child(widgets::button(
                    "duplicates/trash-others",
                    &trash_words,
                    Button::Primary,
                    headless || others.is_empty(),
                    p,
                    move |s: &mut State, _: &mut Tx| crate::actions::ask_trash(s, others.clone()),
                )),
        )
        .child(list)
        .child(caption("Trash others moves them to the Trash, after a confirmation.", p))
}

/// The `duplicates` scene: a pair of folders, a file twice, and a pair chosen with its second
/// folder kept.
pub fn scene(s: &mut State) {
    use model::Side;
    const MB: u64 = 1 << 20;
    let mut next = 0u32;
    let mut side = |path: &str, names: &[&str]| {
        let copies = names
            .iter()
            .map(|n| {
                next += 1;
                (EntryId(next), format!("{path}/{n}").into())
            })
            .collect();
        Side { path: path.into(), copies }
    };
    let photos = ["IMG_0412.jpg", "IMG_0413.jpg", "IMG_0414.jpg", "IMG_0415.jpg"];
    let pair = Row {
        key: 1,
        folders: true,
        title: "Photos 2024 and Photos 2024 (backup)".into(),
        place: "/home/me/Pictures".into(),
        files: 4,
        copies: 8,
        wasted: 4_300 * MB,
        sides: vec![
            side("/home/me/Pictures/Photos 2024", &photos),
            side("/home/me/Pictures/Photos 2024 (backup)", &photos),
        ],
    };
    let albums = ["01.flac", "02.flac"];
    let music = Row {
        key: 9,
        folders: true,
        title: "Album and Album (1)".into(),
        place: "/home/me/Music".into(),
        files: 2,
        copies: 4,
        wasted: 96 * MB,
        sides: vec![side("/home/me/Music/Album", &albums), side("/home/me/Music/Album (1)", &albums)],
    };
    let iso = Row {
        key: 13,
        folders: false,
        title: "ubuntu-24.04.iso".into(),
        place: "/home/me/Downloads".into(),
        files: 1,
        copies: 2,
        wasted: 5_800 * MB,
        sides: vec![
            side("/home/me/Downloads", &["ubuntu-24.04.iso"]),
            side("/home/me/iso", &["ubuntu-24.04.iso"]),
        ],
    };
    let mut iso = iso;
    for x in &mut iso.sides {
        x.path = x.copies[0].1.clone();
    }
    let look = Look {
        rows: Arc::new(vec![pair, music, iso]),
        searched: true,
        skipped: 1_204,
        ..Look::default()
    };
    let rows = Arc::new(DupRows::new(look.rows.clone()));
    let mut t = new_table(rows.clone());
    // Sorted already: the Engine's order.
    t.mark_sorted(Sort {
        col: model::WASTED,
        descending: true,
    });
    t.select_ids([0], Some(0));
    s.duplicates = DuplicatesState {
        look: Arc::new(look),
        rows: Some(rows),
        table: Some(t),
        keep: HashMap::from([(1, 1)]),
        ..DuplicatesState::default()
    };
    table::inspect_cursor(s, |s| s.duplicates.table.as_mut());
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn runtime() -> Runtime<State> {
        let mut s = State::default();
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "duplicates").unwrap().1)(&mut s);
        let mut rt = Runtime::new(
            s,
            crate::shell::view,
            theme::WINDOW,
            Env {
                system_dark: false,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    #[test]
    fn the_chosen_pair_is_in_the_inspector_with_its_kept_folder() {
        let rt = runtime();
        let sel = rt.state.selection.as_ref().expect("the pair is in the Inspector");
        assert_eq!(
            (sel.kind, sel.name.as_str()),
            ("Duplicates", "Photos 2024 and Photos 2024 (backup)")
        );
        let f = facts(&rt.state);
        assert!(
            f.contains(&("Keep".into(), "/home/me/Pictures/Photos 2024 (backup)".into())),
            "{f:?}"
        );
        assert!(rt.find("duplicates/side/1").is_some());
    }

    #[test]
    fn keep_picks_the_side_trash_others_takes_the_rest() {
        let mut rt = runtime();
        click(&mut rt, "duplicates/side/0/keep");
        let st = &rt.state.duplicates;
        let r = st.chosen().unwrap();
        assert_eq!(st.kept(r), 0);
        // The backup's four copies, ids 5 to 8.
        assert_eq!(r.others(0), (5..=8).map(EntryId).collect::<Vec<_>>());
    }

    #[test]
    fn a_row_whose_copies_left_takes_the_inspector_with_it() {
        let mut rt = runtime();
        let mut look = (*rt.state.duplicates.look).clone();
        look.rows = Arc::new(look.rows[1..].to_vec());
        rt.update(move |s, tx| take(s, look, tx));
        assert!(rt.state.selection.is_none());
        assert_eq!(rt.state.duplicates.table.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn keep_starts_on_the_original_not_the_copy() {
        let row = |paths: &[&str]| model::Row {
            key: 0,
            folders: false,
            title: String::new(),
            place: String::new(),
            files: 1,
            copies: paths.len(),
            wasted: 0,
            sides: paths
                .iter()
                .enumerate()
                .map(|(i, p)| model::Side {
                    path: (*p).into(),
                    copies: vec![(EntryId(i as u32), (*p).into())],
                })
                .collect(),
        };
        let original = |paths: &[&str]| paths[row(paths).original()].to_owned();
        assert_eq!(original(&["/p/Photos 2024 copy", "/p/Photos 2024"]), "/p/Photos 2024");
        assert_eq!(original(&["/p/Photos 2024 (backup)", "/p/Photos 2024"]), "/p/Photos 2024");
        assert_eq!(original(&["/a/report (2).pdf", "/a/b/c/report.pdf"]), "/a/b/c/report.pdf");
        assert_eq!(original(&["/a/Copy 3/x.txt", "/a/x copy 2.txt"]), "/a/Copy 3/x.txt");
        // No name reads as a copy: the shortest path, then the first.
        assert_eq!(original(&["/deep/er/x", "/top/x"]), "/top/x");
        assert_eq!(original(&["/a/x", "/b/x"]), "/a/x");
    }

    #[test]
    fn the_inspector_keeps_a_side() {
        let mut rt = runtime();
        assert!(rt.find("inspector/keep/1").is_some(), "Keep is in the Inspector");
        click(&mut rt, "inspector/keep/0/keep");
        let st = &rt.state.duplicates;
        assert_eq!(st.kept(st.chosen().unwrap()), 0);
    }
}
