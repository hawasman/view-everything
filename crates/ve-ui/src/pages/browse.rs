//! Browse: the Entries the Query matches, as a tree (the Locations, folders opening on demand,
//! siblings ordered by On-disk Size) or as a flat list (every match, largest first), on the shared
//! table, with the Categories under them. A row's context menu, double-click and Enter are the
//! entry actions (`crate::actions`); the title row has Saved Queries, Filters and Export CSV.
//! Beside the lists: the Filters column (when open) and the Treemap. Compare with (the Snapshot
//! nearest the Moment) adds the tree's Change column; the dock's lane has the Snapshots.
//!
//! The lists follow the Engine's View, read at the start of each frame ([`poll`]); whatever needs
//! the Index (the tree, the flat list's cells, the Treemap, the Inspector's facts) is read off the
//! UI thread.

use std::collections::HashSet;
use std::sync::Arc;

use rune::{Cx, El, Key, KeyEvent, PointerPress, Tx, col, el, row};
use ve_core::EntryId;
use ve_engine::ui::Page;
use ve_engine::view::{self, View};

use super::{PageDef, RailGroup};
use crate::state::State;
use crate::table::{self, Hooks, Rows as _, Table};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};
use crate::{actions, controls};

mod categories;
mod compare;
mod filters;
mod rows;
mod saved;
mod treemap;

use rows::{FlatRows, TreeAsk, TreeBuilt, TreeRows};
pub use saved::SavedDialog;

pub const PAGE: PageDef = PageDef {
    page: Page::Browse,
    title: "Browse",
    rail: None,
    group: Some(RailGroup::Files),
    has_query: true,
    foot: false,
    shown: super::always,
    view,
    lane: Some(compare::lane),
    facts: Some(facts),
    inspector_body: None,
};

const TREE_KEY: &str = "browse/tree";
const FLAT_KEY: &str = "browse/flat";

/// Browse's part of the window's state.
pub struct BrowseState {
    /// The tree shows; else the flat list.
    pub show_tree: bool,
    /// The View the lists show.
    view: Option<Arc<View>>,
    pub tree: Option<Table>,
    tree_rows: Option<Arc<TreeRows>>,
    pub flat: Option<Table>,
    flat_rows: Option<Arc<FlatRows>>,
    /// The tree's open folders.
    expanded: HashSet<EntryId>,
    /// Counts tree builds asked for, so only the newest one's answer is shown.
    tree_asked: u64,
    /// The tree must be built again (the View changed, or a folder opened or closed).
    tree_stale: bool,
    /// The Query changed since the tree was last built: open what it zooms into.
    new_query: bool,
    /// Show in Browse: the Entry to select once the View of this Query text is in.
    reveal: Option<(EntryId, String)>,
    /// A row to bring into view on the next frame.
    scroll_to: Option<String>,
    /// The Inspector's facts, and the Entry (path) they are of.
    facts: Option<(String, Vec<(String, String)>)>,
    /// The Entry facts are being read for.
    facts_asked: Option<String>,
    pub saved: Option<SavedDialog>,
    /// A new tree was shown: its rows' memos must be dropped on the next frame.
    memos_stale: bool,
    pub filters: filters::FiltersState,
    pub treemap: treemap::TreemapState,
    pub compare: compare::CompareState,
    /// The width of the dock's Snapshot lane, as last laid out.
    compare_lane_w: f32,
    /// The Categories listing their extensions.
    open_categories: HashSet<ve_core::Category>,
}

impl Default for BrowseState {
    fn default() -> BrowseState {
        BrowseState {
            show_tree: true,
            view: None,
            tree: None,
            tree_rows: None,
            flat: None,
            flat_rows: None,
            expanded: HashSet::new(),
            tree_asked: 0,
            tree_stale: false,
            new_query: false,
            reveal: None,
            scroll_to: None,
            facts: None,
            facts_asked: None,
            saved: None,
            memos_stale: false,
            filters: Default::default(),
            treemap: Default::default(),
            compare: Default::default(),
            compare_lane_w: 0.0,
            open_categories: HashSet::new(),
        }
    }
}

impl BrowseState {
    /// The table shown now.
    pub fn shown(&self) -> Option<&Table> {
        if self.show_tree { self.tree.as_ref() } else { self.flat.as_ref() }
    }
}

fn tree(s: &State) -> Option<&Table> {
    s.browse.tree.as_ref()
}

fn tree_mut(s: &mut State) -> Option<&mut Table> {
    s.browse.tree.as_mut()
}

fn flat(s: &State) -> Option<&Table> {
    s.browse.flat.as_ref()
}

fn flat_mut(s: &mut State) -> Option<&mut Table> {
    s.browse.flat.as_mut()
}

/// The Entry row `id` of the tree or flat list shows (a `(removed)` row shows none).
fn entry_of(s: &State, in_tree: bool, id: u32) -> Option<EntryId> {
    if in_tree {
        s.browse
            .tree_rows
            .as_ref()?
            .rows
            .get(id as usize)
            .filter(|r| !r.gone)
            .map(|r| r.entry)
    } else {
        s.browse.flat_rows.as_ref()?.entry(id)
    }
}

/// For each Entry the list shown selects: the Entry, then the folders above it that the list
/// knows (the tree's open folders), nearest first. The Treemap outlines the first it draws.
fn selected_ancestry(s: &State) -> Vec<Vec<EntryId>> {
    let b = &s.browse;
    if !b.show_tree {
        return selected_entries(s, false).into_iter().map(|id| vec![id]).collect();
    }
    let (Some(t), Some(rows)) = (b.tree.as_ref(), b.tree_rows.as_ref()) else {
        return Vec::new();
    };
    t.selected_ids().map(|id| rows.ancestry(id)).filter(|c| !c.is_empty()).collect()
}

/// The Entries a list selects, in its order.
fn selected_entries(s: &State, in_tree: bool) -> Vec<EntryId> {
    let t = if in_tree { tree(s) } else { flat(s) };
    t.map(|t| t.selected_ids().filter_map(|id| entry_of(s, in_tree, id)).collect())
        .unwrap_or_default()
}

fn tree_hooks() -> Hooks {
    Hooks {
        secondary: Some(|s, id, at, _| menu(s, true, id, at)),
        activate: Some(|s, id, tx| activate(s, true, id, tx)),
        toggle: Some(toggle),
    }
}

fn flat_hooks() -> Hooks {
    Hooks {
        secondary: Some(|s, id, at, _| menu(s, false, id, at)),
        activate: Some(|s, id, tx| activate(s, false, id, tx)),
        toggle: None,
    }
}

/// A right-click: the entry menu of the list's selection.
fn menu(s: &mut State, in_tree: bool, id: u32, at: PointerPress) {
    let Some(last) = entry_of(s, in_tree, id) else { return };
    let ids = selected_entries(s, in_tree);
    actions::open_menu(s, ids, last, at);
}

/// Delete on a list: the Trash confirmation of the shown list's selection.
fn trash_selection(s: &mut State) {
    let ids = selected_entries(s, s.browse.show_tree);
    actions::ask_trash(s, ids);
}

/// A double-click or Enter: a folder zooms the Query into it; a file opens.
fn activate(s: &mut State, in_tree: bool, id: u32, _: &mut Tx) {
    if let Some(entry) = entry_of(s, in_tree, id) {
        open_or_zoom(s, entry);
    }
}

/// Zooms into `entry` when it is a folder; opens it otherwise.
fn open_or_zoom(s: &mut State, entry: EntryId) {
    let Some(engine) = s.engine.clone() else { return };
    actions::later(
        "open or zoom",
        move || {
            let index = engine.shared.index.read();
            index.is_live(entry).then(|| (index.is_dir(entry), index.path(entry)))
        },
        move |s, found| match found {
            Some((true, _)) => actions::zoom(s, Some(entry)),
            Some((false, path)) => {
                if let Err(e) = rune::open_path(&path) {
                    actions::say(s, format!("Could not open {}: {e}", path.display()));
                }
            }
            None => {}
        },
    );
}

/// The chevron of tree row `id`: opens or closes its folder.
fn toggle(s: &mut State, id: u32) {
    let Some(entry) = entry_of(s, true, id) else { return };
    if !s.browse.expanded.remove(&entry) {
        s.browse.expanded.insert(entry);
    }
    s.browse.tree_stale = true;
}

/// Show in Browse (`actions::show_in_browse`): selects `id` once the View of `query` is in.
pub fn reveal(s: &mut State, id: EntryId, query: String) {
    s.browse.reveal = Some((id, query));
    // The View may be that Query's already.
    if s.browse
        .view
        .as_ref()
        .is_some_and(|v| s.browse.reveal.as_ref().is_some_and(|(_, q)| *q == v.query))
    {
        s.browse.tree_stale = true;
    }
}

/// `AppSpec::poll` (through `hooks`): follows the Engine's View, builds the tree when it is
/// stale, shows rows the flat list's loader read, and keeps the Inspector's facts current.
/// Returns whether the view must run again.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(row) = s.browse.scroll_to.take() {
        tx.scroll_into_view(row);
        changed = true;
    }
    if std::mem::take(&mut s.browse.memos_stale) {
        tx.invalidate_memos_by_prefix(format!("{TREE_KEY}/m"));
        changed = true;
    }
    if let Some(rows) = &s.browse.flat_rows
        && rows.take_fresh()
    {
        tx.invalidate_memos_by_prefix(format!("{FLAT_KEY}/m"));
        changed = true;
        // The Inspector named a row clicked before it was read: name it now.
        if !s.browse.show_tree && s.selection.as_ref().is_some_and(|x| x.kind == "Entry" && x.id.is_empty()) {
            table::inspect_cursor(s, flat_mut);
        }
    }
    changed |= follow_facts(s);
    changed |= filters::poll(s);
    let Some(engine) = s.engine.clone() else { return changed };
    // Another page shows: the lists catch up when Browse opens.
    if s.page != Page::Browse {
        return changed;
    }
    let latest = engine.shared.view.lock().clone();
    if let Some(latest) = latest.filter(|l| {
        !s.browse
            .view
            .as_ref()
            .is_some_and(|v| view::same(&Some(v.clone()), &Some(l.clone())))
    }) {
        set_view(s, latest, tx);
        changed = true;
    }
    changed |= compare::poll(s);
    changed |= treemap::poll(s);
    if s.browse.tree_stale {
        s.browse.tree_stale = false;
        build(s);
    }
    changed
}

/// A new View: the flat list shows it at once (its cells load as they come into view); the tree
/// is built again off the UI thread.
fn set_view(s: &mut State, latest: Arc<View>, tx: &mut Tx) {
    let Some(engine) = s.engine.clone() else { return };
    let new_query = s.browse.view.as_ref().is_none_or(|v| v.query != latest.query);
    s.browse.new_query |= new_query;
    // What the flat list selected, to select again in the new rows.
    let kept = selected_entries(s, false);
    let cursor = s
        .browse
        .flat
        .as_ref()
        .and_then(|t| t.cursor_id())
        .and_then(|id| entry_of(s, false, id));
    let rows = FlatRows::new(engine.shared.clone(), latest.clone(), s.browse.flat_rows.as_deref());
    s.browse.flat = Some(Table::new(FLAT_KEY, rows::FLAT_COLUMNS, rows.clone()).with_hooks(flat_hooks()));
    s.browse.flat_rows = Some(rows.clone());
    // Rows are keyed by position: what a position showed in the old rows is not this one's.
    tx.invalidate_memos_by_prefix(format!("{FLAT_KEY}/m"));
    s.browse.view = Some(latest.clone());
    // The Inspector's sizes are the Query's: read them again.
    s.browse.facts_asked = None;
    let reveal = s.browse.reveal.as_ref().filter(|(_, q)| *q == latest.query).map(|&(id, _)| id);
    let (want, cursor) = match reveal {
        Some(id) => (vec![id], Some(id)),
        None => (kept, cursor),
    };
    if !want.is_empty() {
        select_in_flat(rows, want, cursor, reveal.is_some());
    }
    s.browse.tree_stale = true;
}

/// Selects `want` in the flat list once their rows are found, off the UI thread (the list can
/// hold many rows).
fn select_in_flat(rows: Arc<FlatRows>, want: Vec<EntryId>, cursor: Option<EntryId>, reveal: bool) {
    let shown = rows.clone();
    actions::later(
        "browse select",
        move || {
            let wanted: HashSet<EntryId> = want.iter().copied().collect();
            let mut found = Vec::new();
            let mut at = None;
            for (pos, id) in rows.entries().iter().enumerate() {
                if wanted.contains(id) {
                    found.push(pos as u32);
                    if Some(*id) == cursor {
                        at = Some(pos as u32);
                    }
                    if found.len() == wanted.len() {
                        break;
                    }
                }
            }
            (found, at)
        },
        move |s, (found, at)| {
            // The list moved on to other rows meanwhile.
            if !s.browse.flat_rows.as_ref().is_some_and(|r| Arc::ptr_eq(r, &shown)) {
                return;
            }
            let Some(t) = s.browse.flat.as_mut() else { return };
            let key = t.select_ids(found, at);
            if !s.browse.show_tree {
                table::inspect_cursor(s, flat_mut);
                if reveal {
                    s.browse.scroll_to = key;
                }
            }
        },
    );
}

/// Builds the tree of the current View off the UI thread.
fn build(s: &mut State) {
    let (Some(engine), Some(view)) = (s.engine.clone(), s.browse.view.clone()) else {
        return;
    };
    s.browse.tree_asked += 1;
    let asked = s.browse.tree_asked;
    let reveal = s.browse.reveal.as_ref().filter(|(_, q)| *q == view.query).map(|&(id, _)| id);
    let comparison = s.browse.compare.result.clone();
    let changes = comparison.is_some();
    let ask = TreeAsk {
        view,
        expanded: s.browse.expanded.clone(),
        sort: s.browse.tree.as_ref().and_then(Table::sort).unwrap_or(rows::TREE_SORT),
        new_query: std::mem::take(&mut s.browse.new_query),
        reveal,
        selected: selected_entries(s, true),
        cursor: s
            .browse
            .tree
            .as_ref()
            .and_then(|t| t.cursor_id())
            .and_then(|id| entry_of(s, true, id)),
        comparison,
    };
    actions::later(
        "browse tree",
        move || rows::build_tree(&engine.shared.index, ask),
        move |s, built| {
            if s.browse.tree_asked == asked {
                show_tree(s, built, reveal.is_some(), changes);
            }
        },
    );
}

/// Shows a built tree, with what it selects; `changes`: with the Change column.
fn show_tree(s: &mut State, built: TreeBuilt, revealed: bool, changes: bool) {
    let TreeBuilt {
        rows,
        expanded,
        mut sort,
        select,
        cursor,
        scroll,
    } = built;
    let columns = if changes { rows::TREE_COLUMNS_CHANGE } else { rows::TREE_COLUMNS };
    // Sorted by Change, and the Change column is gone: back to the first order.
    if sort.col >= columns.len() {
        sort = rows::TREE_SORT;
    }
    let mut t = Table::new(TREE_KEY, columns, rows.clone()).with_hooks(tree_hooks());
    t.mark_sorted(sort);
    let had = !select.is_empty();
    let _ = t.select_ids(select, cursor);
    s.browse.tree = Some(t);
    s.browse.tree_rows = Some(rows);
    s.browse.expanded = expanded;
    if revealed {
        s.browse.reveal = None;
    }
    if had && s.browse.show_tree {
        table::inspect_cursor(s, tree_mut);
    }
    s.browse.scroll_to = scroll.map(|row| format!("{TREE_KEY}/r{row}"));
    // Rows are keyed by position: every position may show another Entry now.
    s.browse.memos_stale = true;
}

fn view(s: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    // The `table` scene's 200,000 rows (#88) under the page's title, in place of the lists.
    if s.table_demo.is_some() {
        return table::demo::page(super::placeholder(&PAGE, p), s, p);
    }
    let b = &s.browse;
    let saved_count = s.settings.settings.saved_queries.len();
    let title = row()
        .key("browse/head")
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(widgets::page_title(PAGE.title, p))
        .child(el().grow(1.0))
        .child(controls::segmented(
            "browse/lists",
            &["Tree", "Flat list"],
            usize::from(!b.show_tree),
            p,
            |s: &mut State, i, _| switch(s, i == 0),
        ))
        .child(widgets::button(
            "browse/saved",
            &if saved_count > 0 {
                format!("Saved · {saved_count}")
            } else {
                "Saved".to_owned()
            },
            Kind::Secondary,
            false,
            p,
            |s: &mut State, _: &mut Tx| saved::open(s),
        ))
        .child(widgets::button(
            "browse/filters",
            &match b.filters.active() {
                0 => "Filters".to_owned(),
                n => format!("Filters · {n}"),
            },
            if b.filters.open { Kind::Primary } else { Kind::Secondary },
            false,
            p,
            |s: &mut State, _: &mut Tx| s.browse.filters.open = !s.browse.filters.open,
        ))
        .child(widgets::button(
            "browse/export",
            "Export CSV",
            Kind::Secondary,
            b.view.is_none(),
            p,
            |s: &mut State, _: &mut Tx| actions::export_csv(s, None),
        ));
    let list = if b.show_tree {
        table::view(s, tree, tree_mut, p)
    } else {
        table::view(s, flat, flat_mut, p)
    };
    let empty = b.shown().is_none().then(|| widgets::caption(waiting(s), p));
    let capped = b
        .flat_rows
        .as_ref()
        .filter(|r| !b.show_tree && r.view.flat.len() > r.len())
        .map(|r| {
            widgets::caption(
                &format!(
                    "Listing the {} largest of the {} Entries the Query matches: narrow the Query to list the rest. Export CSV writes them all.",
                    table::count(r.len()),
                    table::count(r.view.flat.len())
                ),
                p,
            )
            .key("browse/capped")
        });
    // The lists over the Categories; beside them the Filters column (when open) and the Treemap.
    // The lists take two thirds of what is left beyond each side's least width; the tree keeps
    // room for its Name at every depth (#152). The Treemap re-lays out as Filters opens and closes.
    let comparing = b.compare.result.is_some();
    let tree_min = match (b.show_tree, comparing) {
        (false, _) => 0.0,
        (true, false) => rows::tree_min_w(rows::TREE_COLUMNS),
        (true, true) => rows::tree_min_w(rows::TREE_COLUMNS_CHANGE),
    };
    let lists = col()
        .key("browse/lists-column")
        .w(0.0)
        // The Change column needs more room still.
        .grow(if comparing { 3.0 } else { 2.0 })
        .min_w(categories::MIN_W.max(tree_min))
        .h_full()
        .gap(theme::INNER)
        .children(empty)
        .children(capped)
        .child(col().key("browse/list").w_full().grow(1.0).min_h(0.0).child(list))
        .child(categories::view(s, p));
    let open = b.filters.open;
    let side = row()
        .key("browse/side")
        .w(0.0)
        .grow(1.0)
        .min_w(if open {
            filters::WIDTH + theme::GAP + treemap::MIN_W
        } else {
            treemap::MIN_W
        })
        .h_full()
        .gap(theme::GAP)
        .children(open.then(|| filters::view(s, p)))
        .child(
            col()
                .key("browse/treemap-column")
                .grow(1.0)
                .min_w(treemap::MIN_W)
                .h_full()
                .child(treemap::view(s, cx, p)),
        );
    let body = row()
        .key("browse/body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(theme::GAP)
        .child(lists)
        // Delete, which the table leaves, moves the selection to the Trash through the shared
        // confirmation, as the context menu's Move to Trash… does (#151). On the body, not the
        // lists: a click on the Treemap selects in the lists and focuses this (the nearest
        // ancestor with `on_key`), so Delete acts on a Treemap selection too (#163).
        .on_key(|s: &mut State, ev: &KeyEvent, _: &mut Tx| {
            if ev.key != Key::Delete || ev.mods.cmd || ev.mods.alt {
                return false;
            }
            trash_selection(s);
            true
        })
        .child(side);
    let mut page = col()
        .key("page/browse")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(theme::GAP)
        .child(title)
        .children(actions::note(s, p))
        .child(body)
        .children(actions::view(s, cx, p));
    if let Some(dialog) = &b.saved {
        page = page.child(dialog.view(s, cx.window_size(), p));
    }
    page
}

/// What the page says while it has no list to show.
fn waiting(s: &State) -> &'static str {
    match (&s.engine, &s.browse.view) {
        (None, _) => "No Index is loaded in this window.",
        (Some(_), None) => "Reading the Index…",
        (Some(_), Some(_)) => "Listing…",
    }
}

/// Shows the tree (`true`) or the flat list. Each keeps its own selection; the Inspector shows
/// the cursor's Entry of the list shown, or keeps what it showed when that list selects nothing.
fn switch(s: &mut State, to_tree: bool) {
    if s.browse.show_tree == to_tree {
        return;
    }
    s.browse.show_tree = to_tree;
    let get = if to_tree { tree_mut } else { flat_mut };
    if get(s).is_some_and(|t| t.selection().count() > 0) {
        table::inspect_cursor(s, get);
    }
}

/// The Inspector's facts of the Entry it shows, read off the UI thread when it changes.
fn facts(s: &State) -> Vec<(String, String)> {
    let shown = s.selection.as_ref().filter(|x| x.kind == "Entry").map(|x| x.id.as_str());
    match &s.browse.facts {
        Some((of, facts)) if Some(of.as_str()) == shown => facts.clone(),
        _ => Vec::new(),
    }
}

/// Reads the facts of the Entry the Inspector shows, once per Entry. Returns whether the shown
/// facts changed.
fn follow_facts(s: &mut State) -> bool {
    let Some(path) = s
        .selection
        .as_ref()
        .filter(|x| x.kind == "Entry" && !x.id.is_empty())
        .map(|x| x.id.clone())
    else {
        return false;
    };
    if s.browse.facts_asked.as_deref() == Some(path.as_str()) {
        return false;
    }
    s.browse.facts_asked = Some(path.clone());
    let Some(engine) = s.engine.clone() else { return false };
    actions::later(
        "entry facts",
        move || {
            let index = engine.shared.index.read();
            let view = engine.shared.view.lock().clone();
            let facts = index
                .find_path(std::path::Path::new(&path))
                .map(|id| entry_facts(&index, view.as_deref(), id))
                .unwrap_or_default();
            (path, facts)
        },
        |s, (path, facts)| s.browse.facts = Some((path, facts)),
    );
    false
}

/// What the Inspector says of an Entry: its sizes (Filtered by the Query), files, modified time
/// and Owner.
fn entry_facts(index: &ve_core::Index, view: Option<&View>, id: EntryId) -> Vec<(String, String)> {
    use ve_engine::format::{count, size};
    let totals = match view {
        Some(v) => v.filter.totals(index, id),
        None => return Vec::new(),
    };
    let mut facts = vec![
        ("On disk".to_owned(), size(totals.on_disk)),
        ("Size".to_owned(), size(totals.logical)),
    ];
    if index.is_dir(id) {
        facts.push(("Files".to_owned(), count(totals.files)));
    }
    let nanos = index.modified(id);
    if nanos != 0 {
        facts.push(("Modified".to_owned(), ve_ui_model::format::time(nanos)));
    }
    let owner = index.entry_owner(id).map_or_else(|| "—".to_owned(), |o| o.name.clone());
    facts.push(("Owner".to_owned(), owner));
    facts
}

/// The headless scene: a tree of two Locations, one open two levels deep, a row selected.
/// The View of every Entry of `index`, for a headless scene.
fn view_of_index(index: &ve_core::Index) -> Arc<View> {
    let categories = ve_core::CategoryMap::builtin();
    Arc::new(View::compute(index, "", None, &categories, &mut view::FileOrder::default()))
}

pub fn scene(s: &mut State) {
    treemap::scene(s);
    const DAY: i64 = 86_400_000_000_000;
    let now = s.reading.now * 1_000_000_000;
    let rows = Arc::new(rows::scene_tree(&[
        ("Data", 0, Some(true), 412_000_000_000, 1_204_311, now - DAY),
        ("Projects", 1, Some(true), 188_000_000_000, 802_114, now - 2 * DAY),
        ("view-everything", 2, Some(false), 61_000_000_000, 120_455, now - 3_600_000_000_000),
        ("photos-2025", 2, Some(false), 54_000_000_000, 18_220, now - 9 * DAY),
        ("game-assets.pak", 2, None, 21_400_000_000, 0, now - 30 * DAY),
        ("Videos", 1, Some(false), 140_000_000_000, 2_311, now - 4 * DAY),
        ("Downloads", 1, Some(false), 52_000_000_000, 4_022, now - DAY / 2),
        ("backup-2024-11.tar.zst", 1, None, 32_000_000_000, 0, now - 40 * DAY),
        ("System", 0, Some(false), 96_000_000_000, 381_200, now - 7 * DAY),
    ]));
    let mut t = Table::new(TREE_KEY, rows::TREE_COLUMNS, rows.clone()).with_hooks(tree_hooks());
    t.mark_sorted(rows::TREE_SORT);
    let _ = t.select_ids([2], Some(2));
    s.browse.tree = Some(t);
    s.browse.tree_rows = Some(rows);
    table::inspect_cursor(s, tree_mut);
    s.browse.facts = s.selection.as_ref().map(|x| {
        (
            x.id.clone(),
            vec![
                ("On disk".to_owned(), "56.8 GB".to_owned()),
                ("Size".to_owned(), "53.3 GB".to_owned()),
                ("Files".to_owned(), "120,455".to_owned()),
                ("Owner".to_owned(), "hassan".to_owned()),
            ],
        )
    });
    s.browse.facts_asked = s.selection.as_ref().map(|x| x.id.clone());
}

#[cfg(test)]
mod tests;
