//! Browse's two lists as `table::Rows`: the flat list (every Entry the Query matches, largest
//! first) and the tree (the Locations, and under every open folder what the Query leaves in it;
//! while comparing with a Snapshot, a Change column and the folders gone since as `(removed)`).
//!
//! Neither reads the Index on the UI thread. The flat list can hold every Entry of the Index, so
//! its cells are read for the rows in view only, by a loader thread, and kept in a bounded cache
//! by Entry; a new View's list starts from the last one's cells (shown until read again), and a
//! row never read draws blank until [`FlatRows::take_fresh`] says the loader filled it. The
//! tree is read whole off the UI thread ([`build_tree`]): only open folders are listed.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering as Atomic};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use crate::theme;
use ve_core::snapshot::Comparison;
use ve_core::{EntryId, Index};
use ve_engine::Shared;
use ve_engine::format::{count, size};
use ve_engine::ui::Selection as Inspected;
use ve_engine::view::{self, Focus, View};
use ve_ui_model::format::time;

use crate::table::{Column, Lead, Rows, Sort};

/// Rows of the flat list whose cells the cache keeps before it starts over.
const CACHED: usize = 8192;

/// The most rows the flat list shows: the largest Entries the Query matches. Rune keeps a key for
/// every row of a virtual list and rebuilds them all whenever the row count changes (a new Query,
/// or a View recomputed while a Sync fills the Index): over the 5 million Entries of a home folder
/// that took 0.4 to 1.2 s a frame. At this many it stays near a frame's budget; narrowing the
/// Query lists the rest, and Export CSV writes them all.
pub const FLAT_MAX: usize = 100_000;

const fn column(title: &'static str, width: Option<f32>, end: bool, bar: bool) -> Column {
    Column { title, width, end, bar }
}

pub const FLAT_COLUMNS: &[Column] = &[
    column("Name", None, false, false),
    column("Folder", None, false, false),
    column("On disk", Some(80.0), true, false),
    column("Size", Some(80.0), true, false),
    column("Files", Some(72.0), true, false),
    column("Modified", Some(128.0), false, false),
    column("Owner", Some(96.0), false, false),
];

pub const TREE_COLUMNS: &[Column] = &[
    column("Name", None, false, false),
    column("On disk", Some(72.0), true, false),
    column("Size", Some(72.0), true, false),
    column("%", Some(80.0), true, true),
    column("Files", Some(64.0), true, false),
    column("Modified", Some(120.0), false, false),
];

/// The tree's columns while comparing with a Snapshot: Change last.
pub const TREE_COLUMNS_CHANGE: &[Column] = &[
    column("Name", None, false, false),
    column("On disk", Some(72.0), true, false),
    column("Size", Some(72.0), true, false),
    column("%", Some(80.0), true, true),
    column("Files", Some(64.0), true, false),
    column("Modified", Some(120.0), false, false),
    column("Change", Some(112.0), true, false),
];

/// The least room the tree's Name keeps, indent and chevron included, as rc.1's tree did (#152).
const NAME_MIN: f32 = 144.0;

/// The least width a tree with `columns` fits in with [`NAME_MIN`] left for the Name: the
/// fixed columns, the gaps between the cells and the row's padding.
pub fn tree_min_w(columns: &[Column]) -> f32 {
    let fixed: f32 = columns.iter().filter_map(|c| c.width).sum();
    fixed + (columns.len() - 1) as f32 * theme::GAP + 2.0 * theme::GAP + NAME_MIN
}

/// The Change column's place in [`TREE_COLUMNS_CHANGE`].
#[cfg(test)]
pub const CHANGE_COL: usize = 6;

/// How a new tree is ordered until a header is clicked: On disk, largest first.
pub const TREE_SORT: Sort = Sort { col: 1, descending: true };

/// The Inspector's line for an Entry.
fn inspected(path: String, name: String) -> Inspected {
    Inspected {
        kind: "Entry",
        id: path,
        name,
    }
}

/// A Files cell: folders alone have one.
fn files(index: &Index, id: EntryId, files: u64) -> String {
    if index.is_dir(id) { count(files) } else { String::new() }
}

/// A Modified cell; unknown is a dash.
fn modified(nanos: i64) -> String {
    if nanos == 0 { "—".to_owned() } else { time(nanos) }
}

/// A lock whose holder panicked still guards plain data: take it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One flat-list row's cells, and its path for the Inspector (empty for an Entry that left the
/// Index, which draws blank and is not read again).
#[derive(Default)]
struct FlatRow {
    cells: [String; 7],
    path: String,
}

/// The flat list over one View.
pub struct FlatRows {
    shared: Arc<Shared>,
    pub view: Arc<View>,
    /// The rows: the View's flat list, at most [`FLAT_MAX`] of it.
    entries: Vec<EntryId>,
    me: Weak<FlatRows>,
    cache: Mutex<HashMap<EntryId, Arc<FlatRow>>>,
    /// The previous View's cells, shown until these are read.
    prior: HashMap<EntryId, Arc<FlatRow>>,
    /// Rows drawn blank, for the loader to read.
    pending: Mutex<HashSet<u32>>,
    loading: AtomicBool,
    /// The loader filled rows since the last [`FlatRows::take_fresh`].
    fresh: AtomicBool,
}

impl FlatRows {
    /// The flat list of `view`, starting from the cells `prior` (the last View's list) read.
    pub fn new(shared: Arc<Shared>, view: Arc<View>, prior: Option<&FlatRows>) -> Arc<FlatRows> {
        let prior = prior.map(|p| lock(&p.cache).clone()).unwrap_or_default();
        let entries = view.flat.iter().take(FLAT_MAX).copied().collect();
        Arc::new_cyclic(|me| FlatRows {
            shared,
            view,
            entries,
            me: me.clone(),
            cache: Mutex::default(),
            prior,
            pending: Mutex::default(),
            loading: AtomicBool::new(false),
            fresh: AtomicBool::new(false),
        })
    }

    /// The Entry row `id` shows.
    pub fn entry(&self, id: u32) -> Option<EntryId> {
        self.entries.get(id as usize).copied()
    }

    /// The rows, in the View's order (largest first).
    pub fn entries(&self) -> &[EntryId] {
        &self.entries
    }

    /// Whether the loader filled rows since the last call: their blank rows must be built again.
    pub fn take_fresh(&self) -> bool {
        self.fresh.swap(false, Atomic::AcqRel)
    }

    /// Row `id`'s cells as read for this View.
    fn cached(&self, id: u32) -> Option<Arc<FlatRow>> {
        let entry = self.entry(id)?;
        lock(&self.cache).get(&entry).cloned()
    }

    /// Row `id`'s cells as read for this View, else for the last one.
    fn known(&self, id: u32) -> Option<Arc<FlatRow>> {
        self.cached(id).or_else(|| self.entry(id).and_then(|e| self.prior.get(&e).cloned()))
    }

    /// Row `id`'s cells: this View's, else the last View's (and it is read again).
    fn shown(&self, id: u32) -> Option<Arc<FlatRow>> {
        if let Some(row) = self.cached(id) {
            return Some(row);
        }
        self.request(id);
        self.known(id)
    }

    /// Has the loader read row `id`.
    fn request(&self, id: u32) {
        lock(&self.pending).insert(id);
        if self.loading.swap(true, Atomic::AcqRel) {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        if std::thread::Builder::new()
            .name("ve-ui browse rows".into())
            .spawn(move || me.load())
            .is_err()
        {
            self.loading.store(false, Atomic::Release);
        }
    }

    /// The loader: reads the pending rows until none is left.
    fn load(&self) {
        loop {
            let ids = std::mem::take(&mut *lock(&self.pending));
            if ids.is_empty() {
                self.loading.store(false, Atomic::Release);
                // A row asked for between the take and the store would wait for nothing.
                if lock(&self.pending).is_empty() || self.loading.swap(true, Atomic::AcqRel) {
                    return;
                }
                continue;
            }
            let read: Vec<(EntryId, Arc<FlatRow>)> = {
                let index = self.shared.index.read();
                // An Entry that left the Index is kept blank, so it is not asked for again.
                ids.iter()
                    .filter_map(|&id| Some((self.entry(id)?, Arc::new(self.read(&index, id).unwrap_or_default()))))
                    .collect()
            };
            {
                let mut cache = lock(&self.cache);
                if cache.len() + read.len() > CACHED {
                    cache.clear();
                }
                cache.extend(read);
            }
            self.fresh.store(true, Atomic::Release);
            crate::actions::wake();
        }
    }

    fn read(&self, index: &Index, id: u32) -> Option<FlatRow> {
        let entry = self.entry(id).filter(|&e| index.is_live(e))?;
        let totals = self.view.filter.totals(index, entry);
        let folder = index.parent(entry).map(|p| index.path(p).display().to_string());
        Some(FlatRow {
            cells: [
                index.display_name(entry).into_owned(),
                folder.unwrap_or_default(),
                size(totals.on_disk),
                size(totals.logical),
                files(index, entry, totals.files),
                modified(index.modified(entry)),
                index.entry_owner(entry).map(|o| o.name.clone()).unwrap_or_default(),
            ],
            path: index.path(entry).display().to_string(),
        })
    }
}

impl Rows for FlatRows {
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        // Once per row: the first cell asks for all of them.
        let row = if col == 0 { self.shown(id) } else { self.known(id) };
        row.map_or(Cow::Borrowed(""), |row| Cow::Owned(row.cells[col].clone()))
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let index = self.shared.index.read();
        let mut ids: Vec<u32> = (0..self.len() as u32).collect();
        let entries = &self.entries;
        let filter = &self.view.filter;
        let by: Box<dyn Fn(u32, u32) -> Ordering> = match col {
            0 => {
                let names: Vec<String> = entries.iter().map(|&e| index.display_name(e).to_lowercase()).collect();
                Box::new(move |a, b| names[a as usize].cmp(&names[b as usize]))
            }
            1 => {
                let folders: Vec<String> = entries
                    .iter()
                    .map(|&e| index.parent(e).map(|p| index.path(p).display().to_string()).unwrap_or_default())
                    .collect();
                Box::new(move |a, b| folders[a as usize].cmp(&folders[b as usize]))
            }
            6 => {
                let owners: Vec<String> = entries
                    .iter()
                    .map(|&e| index.entry_owner(e).map(|o| o.name.clone()).unwrap_or_default())
                    .collect();
                Box::new(move |a, b| owners[a as usize].cmp(&owners[b as usize]))
            }
            _ => {
                let keys: Vec<i64> = entries
                    .iter()
                    .map(|&e| match col {
                        2 => filter.totals(&index, e).on_disk as i64,
                        3 => filter.totals(&index, e).logical as i64,
                        4 if index.is_dir(e) => filter.totals(&index, e).files as i64,
                        4 => -1,
                        _ => index.modified(e),
                    })
                    .collect();
                Box::new(move |a, b| keys[a as usize].cmp(&keys[b as usize]))
            }
        };
        // Ties keep the View's order (largest first), so a sort is deterministic.
        ids.sort_by(|&a, &b| if descending { by(b, a) } else { by(a, b) }.then(a.cmp(&b)));
        ids
    }

    fn inspect(&self, id: u32) -> Inspected {
        if let Some(row) = self.known(id).filter(|r| !r.path.is_empty()) {
            return inspected(row.path.clone(), row.cells[0].clone());
        }
        // A row clicked before the loader read it (it reads the rows in view at once): its place.
        inspected(String::new(), format!("Row {}", id + 1))
    }
}

/// One tree row.
#[derive(Clone, Debug)]
pub struct TreeRow {
    /// The Entry; for a `(removed)` row, the folder it was in (it stands for no Entry).
    pub entry: EntryId,
    /// A folder the Snapshot compared with had and the Index no longer has.
    pub gone: bool,
    /// The row of its folder, `None` for a Location.
    parent: Option<u32>,
    depth: u16,
    open: Option<bool>,
    /// The cells of [`TREE_COLUMNS_CHANGE`]; the last is blank while not comparing.
    cells: [String; 7],
    /// What each column sorts by: name, then the numbers.
    name_key: String,
    numbers: [i64; 6],
    share: f32,
    pub path: String,
}

/// The tree as it is shown: rows in display order (ids are positions when built).
#[derive(Default)]
pub struct TreeRows {
    pub rows: Vec<TreeRow>,
}

impl TreeRows {
    /// The Entry of row `id`, then those of the folders above it in the tree, nearest first;
    /// empty for a `(removed)` row.
    pub fn ancestry(&self, id: u32) -> Vec<EntryId> {
        if self.rows.get(id as usize).is_none_or(|r| r.gone) {
            return Vec::new();
        }
        std::iter::successors(Some(id), |&i| self.rows[i as usize].parent)
            .map(|i| self.rows[i as usize].entry)
            .collect()
    }

    /// The rows in tree order with siblings ordered by `by`: every folder's rows follow it.
    fn order(&self, by: Sort) -> Vec<u32> {
        let mut children: Vec<Vec<u32>> = vec![Vec::new(); self.rows.len()];
        let mut roots = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            match r.parent {
                Some(p) => children[p as usize].push(i as u32),
                None => roots.push(i as u32),
            }
        }
        let cmp = |a: &u32, b: &u32| {
            let (x, y) = (&self.rows[*a as usize], &self.rows[*b as usize]);
            let o = match by.col {
                0 => x.name_key.cmp(&y.name_key),
                c => x.numbers[(c - 1).min(5)].cmp(&y.numbers[(c - 1).min(5)]),
            };
            if by.descending { o.reverse() } else { o }.then(a.cmp(b))
        };
        roots.sort_by(cmp);
        for c in &mut children {
            c.sort_by(cmp);
        }
        let mut out = Vec::with_capacity(self.rows.len());
        let mut stack: Vec<u32> = roots.into_iter().rev().collect();
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(children[i as usize].iter().rev());
        }
        out
    }

    /// The same rows, laid out in `by`'s order (ids become the new positions).
    fn ordered(mut self, by: Sort) -> TreeRows {
        let order = self.order(by);
        let mut new_of = vec![0u32; self.rows.len()];
        for (new, &old) in order.iter().enumerate() {
            new_of[old as usize] = new as u32;
        }
        let mut old: Vec<Option<TreeRow>> = std::mem::take(&mut self.rows).into_iter().map(Some).collect();
        let rows = order
            .iter()
            .map(|&i| {
                let mut r = old[i as usize].take().expect("each row once");
                r.parent = r.parent.map(|p| new_of[p as usize]);
                r
            })
            .collect();
        TreeRows { rows }
    }
}

impl Rows for TreeRows {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        Cow::Borrowed(&self.rows[id as usize].cells[col])
    }

    fn bar(&self, id: u32) -> f32 {
        self.rows[id as usize].share
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        self.order(Sort { col, descending })
    }

    fn inspect(&self, id: u32) -> Inspected {
        let r = &self.rows[id as usize];
        inspected(r.path.clone(), r.cells[0].clone())
    }

    fn lead(&self, id: u32) -> Option<Lead> {
        let r = &self.rows[id as usize];
        Some(Lead {
            depth: r.depth,
            open: r.open,
        })
    }
}

/// What a tree is built from.
pub struct TreeAsk {
    pub view: Arc<View>,
    /// The folders open now.
    pub expanded: HashSet<EntryId>,
    pub sort: Sort,
    /// The Query changed: open the folder it zooms into, with its ancestors, as rc.1 did.
    pub new_query: bool,
    /// Show in Browse: open the folders above this Entry and select it.
    pub reveal: Option<EntryId>,
    /// The Entries selected now and the cursor's, to select again.
    pub selected: Vec<EntryId>,
    pub cursor: Option<EntryId>,
    /// Compare with: the Index compared with a Snapshot, for the Change column.
    pub comparison: Option<Arc<Comparison>>,
}

/// A built tree, and what to select in it.
pub struct TreeBuilt {
    pub rows: Arc<TreeRows>,
    pub expanded: HashSet<EntryId>,
    pub sort: Sort,
    pub select: Vec<u32>,
    pub cursor: Option<u32>,
    /// Bring this row into view: the revealed Entry, or the folder a new Query zoomed into.
    pub scroll: Option<u32>,
}

/// Lists the Locations and, under every open folder, what the Query leaves in it. Takes the
/// Index's read lock: call it off the UI thread.
pub fn build_tree(index: &ve_scan::SharedIndex, ask: TreeAsk) -> TreeBuilt {
    let index = index.read();
    let TreeAsk {
        view,
        mut expanded,
        sort,
        new_query,
        reveal,
        selected,
        cursor,
        comparison,
    } = ask;
    let mut focus = None;
    if new_query {
        match view.focus {
            Focus::Folder(f) => {
                expanded.extend(std::iter::successors(Some(f), |&p| index.parent(p)));
                focus = Some(f);
            }
            // With an empty Query every Location is shown: opening them all would bury the list.
            Focus::Index if !view.query.trim().is_empty() => {
                for root in view::shown_location_roots(&index, &view.filter) {
                    let folder = view::descend(&index, &view.filter, root);
                    expanded.extend(std::iter::successors(Some(folder), |&p| index.parent(p)));
                }
            }
            Focus::Index => {}
        }
    }
    if let Some(id) = reveal.filter(|&id| index.is_live(id)) {
        expanded.extend(std::iter::successors(index.parent(id), |&p| index.parent(p)));
    }
    let rows = list(&index, &view, &expanded, comparison.as_deref()).ordered(sort);
    let at: HashMap<EntryId, u32> = rows
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.gone)
        .map(|(i, r)| (r.entry, i as u32))
        .collect();
    let (select, cursor) = match reveal.and_then(|id| at.get(&id).copied()) {
        Some(row) => (vec![row], Some(row)),
        None => (
            selected.iter().filter_map(|id| at.get(id).copied()).collect(),
            cursor.and_then(|id| at.get(&id).copied()),
        ),
    };
    let scroll = match reveal {
        Some(_) => cursor,
        None => focus.and_then(|f| at.get(&f).copied()),
    };
    TreeBuilt {
        rows: Arc::new(rows),
        expanded,
        sort,
        select,
        cursor,
        scroll,
    }
}

/// The rows: every Location, and the children the Query shows of each open folder, depth first.
/// With a comparison and no Query, the folders the Snapshot had there and are gone are among them.
fn list(index: &Index, view: &View, expanded: &HashSet<EntryId>, comparison: Option<&Comparison>) -> TreeRows {
    let mut rows = Vec::new();
    // Removed folders show in an unfiltered tree only: a Query's sizes are not the Snapshot's.
    let removed = comparison.filter(|_| view.query.trim().is_empty());
    if let Some(c) = removed {
        rows.extend(c.removed_roots().iter().map(|r| gone_row(r, EntryId(0), None, 0)));
    }
    let roots: Vec<EntryId> = index.volumes().map(|(_, v)| v.root).collect();
    let mut stack: Vec<(EntryId, Option<u32>, u16)> = shown(index, view, roots).into_iter().rev().map(|id| (id, None, 0)).collect();
    while let Some((id, parent, depth)) = stack.pop() {
        let row = rows.len() as u32;
        let children = shown(index, view, index.children(id).collect());
        let gone = removed.map_or(&[][..], |c| c.removed_in(id));
        let open = (!children.is_empty() || !gone.is_empty()).then(|| expanded.contains(&id));
        rows.push(tree_row(index, view, comparison, id, parent, depth, open));
        if open == Some(true) {
            // Their place among their siblings is the order's to find.
            rows.extend(gone.iter().map(|r| gone_row(r, id, Some(row), depth + 1)));
            stack.extend(children.into_iter().rev().map(|c| (c, Some(row), depth + 1)));
        }
    }
    TreeRows { rows }
}

/// A `(removed)` row: a folder of `parent` (row `parent_row`) the Snapshot had. It has no size
/// now, so it ranks by its Change alone.
fn gone_row(r: &ve_core::snapshot::Removed, parent: EntryId, parent_row: Option<u32>, depth: u16) -> TreeRow {
    let name = format!("{} (removed)", r.name);
    TreeRow {
        entry: parent,
        gone: true,
        parent: parent_row,
        depth,
        open: None,
        cells: [
            name.clone(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            format!("−{}", size(r.on_disk)),
        ],
        name_key: name.to_lowercase(),
        numbers: [0, 0, 0, -1, 0, -(r.on_disk as i64)],
        share: 0.0,
        path: String::new(),
    }
}

/// `ids` the Query leaves in the tree.
fn shown(index: &Index, view: &View, mut ids: Vec<EntryId>) -> Vec<EntryId> {
    ids.retain(|&id| index.is_live(id) && view.filter.is_shown(id));
    ids
}

fn tree_row(
    index: &Index,
    view: &View,
    comparison: Option<&Comparison>,
    id: EntryId,
    parent: Option<u32>,
    depth: u16,
    open: Option<bool>,
) -> TreeRow {
    let totals = view.filter.totals(index, id);
    let whole = match index.parent(id) {
        Some(p) => view.filter.totals(index, p).on_disk,
        None => view.total.on_disk,
    };
    let share = if whole > 0 { totals.on_disk as f64 / whole as f64 } else { 1.0 };
    let name = index.display_name(id).into_owned();
    let nanos = index.modified(id);
    let file_count = if index.is_dir(id) { totals.files as i64 } else { -1 };
    let change = comparison.and_then(|c| c.change(index, id));
    TreeRow {
        entry: id,
        gone: false,
        parent,
        depth,
        open,
        cells: [
            name.clone(),
            size(totals.on_disk),
            size(totals.logical),
            format!("{:.1}%", share * 100.0),
            files(index, id, totals.files),
            modified(nanos),
            change.map(ve_ui_model::compare::change_text).unwrap_or_default(),
        ],
        name_key: name.to_lowercase(),
        numbers: [
            totals.on_disk as i64,
            totals.logical as i64,
            totals.on_disk as i64,
            file_count,
            nanos,
            change.map_or(0, |c| c.on_disk),
        ],
        share: share as f32,
        path: index.path(id).display().to_string(),
    }
}

/// A row of the headless scene's tree: name, depth, open, On-disk Size, files, modified (nanos).
pub type SceneRow<'a> = (&'a str, u16, Option<bool>, u64, u64, i64);

/// A tree of fixed rows, for the headless scene.
pub fn scene_tree(rows: &[SceneRow]) -> TreeRows {
    let mut parents: Vec<u32> = Vec::new();
    let mut out: Vec<TreeRow> = Vec::new();
    for (i, &(name, depth, open, on_disk, files, nanos)) in rows.iter().enumerate() {
        parents.truncate(depth as usize);
        let parent = parents.last().copied();
        let roots: u64 = rows.iter().filter(|r| r.1 == 0).map(|r| r.3).sum();
        let whole = parent.map_or(roots, |p| rows[p as usize].3).max(1);
        let share = on_disk as f64 / whole as f64;
        let path = match parent {
            Some(p) => format!("{}/{name}", out[p as usize].path),
            None => format!("/{name}"),
        };
        out.push(TreeRow {
            entry: EntryId(i as u32),
            gone: false,
            parent,
            depth,
            open,
            cells: [
                name.to_owned(),
                size(on_disk),
                size(on_disk - on_disk / 16),
                format!("{:.1}%", share * 100.0),
                if open.is_some() { count(files) } else { String::new() },
                modified(nanos),
                String::new(),
            ],
            name_key: name.to_lowercase(),
            numbers: [
                on_disk as i64,
                (on_disk - on_disk / 16) as i64,
                on_disk as i64,
                files as i64,
                nanos,
                0,
            ],
            share: share as f32,
            path,
        });
        parents.push(i as u32);
    }
    TreeRows { rows: out }
}
