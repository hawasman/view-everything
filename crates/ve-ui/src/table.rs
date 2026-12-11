//! The one table every list in the window uses (Browse, Cleaner, Duplicates, Performance, Apps,
//! Work, Network): a sticky header whose columns sort (an arrow on the sorted one), a size bar
//! inside a size cell, the row count and the rows in view, a jump to the top, hover, keyboard
//! navigation and multi-select. Only the rows in view are built; there is no pager.
//!
//! A page keeps a [`Table`] in its state and draws it with [`view`]; the rows come from its
//! [`Rows`]. What the spikes (#83, #138) measured shapes it: rows keyed by position, a `memo` per
//! row and per row's text, no overscan, a budget of text cells per frame, sorts off the UI
//! thread. The README's "How it is built" has the whole API.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use rune::{El, GrowthSpec, Key, KeyEvent, Mods, PointerPress, ScrollSpec, Tx, Waker, col, el, memo, row, text};
use ve_engine::ui::Selection as Inspected;

use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets;

pub mod demo;
mod selection;

pub use selection::Selection;

/// Text cells a frame shapes in full (unlimited headless, where `--snap` draws one frame), across a table's rows. Rune costs about 0.12 to 0.2 ms per
/// mounted row with text at an idle clock (#83); rows past the budget are placeholders (height,
/// fill, no text) and come in full on the next frames, so a frame that brings in a whole viewport
/// (a jump, Page Down, a finished sort) spreads over three frames. 15 cells (five rows of three
/// columns) is what kept Page Down near 8 ms in the window (#88); 32, the spike's, went to 10.
const CELLS_PER_FRAME: usize = 15;

fn cells_per_frame(per_frame: usize) -> usize {
    if rune::is_headless() { usize::MAX } else { per_frame }
}

/// Every table in the window, for [`poll`]. A page with a table adds one line here.
const TABLES: &[fn(&mut State) -> Option<&mut Table>] = &[
    |s| s.table_demo.as_mut(),
    |s| s.browse.tree.as_mut(),
    |s| s.browse.flat.as_mut(),
    |s| s.performance.table.as_mut(),
    |s| s.apps.installed.as_mut(),
    |s| s.apps.starts.as_mut(),
    |s| s.cleaner.table.as_mut(),
    |s| s.duplicates.table.as_mut(),
    |s| s.work.locations.as_mut(),
    |s| s.work.proposed.as_mut(),
    |s| s.network.programs.as_mut(),
    |s| s.network.connections.as_mut(),
];

/// How a page reaches its table from the window's state, in handlers.
pub type Get = fn(&State) -> Option<&Table>;
pub type GetMut = fn(&mut State) -> Option<&mut Table>;

/// A column: its header, its width (`None` takes the space left), and how its cells draw.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub title: &'static str,
    pub width: Option<f32>,
    /// Numbers sit at the cell's end.
    pub end: bool,
    /// A bar under the text, [`Rows::bar`] long: the size bar. Needs a `width`.
    pub bar: bool,
}

/// What a table shows. Rows are addressed by a stable id (`0..len`) that a sort does not change.
pub trait Rows: Send + Sync + 'static {
    fn len(&self) -> usize;
    /// The text of row `id`'s cell in column `col`.
    fn cell(&self, id: u32, col: usize) -> Cow<'_, str>;
    /// How long row `id`'s bar is, 0 to 1 (the column with `bar`).
    fn bar(&self, _id: u32) -> f32 {
        0.0
    }
    /// Every id, ordered by column `col`. Runs off the UI thread.
    fn sorted(&self, col: usize, descending: bool) -> Vec<u32>;
    /// What the Inspector shows for row `id`.
    fn inspect(&self, id: u32) -> Inspected;
    /// Where row `id` sits in a tree, for a list that is one (Browse's tree): its Name cell is
    /// indented `depth` steps and, for a folder, has a chevron that runs [`Hooks::toggle`].
    fn lead(&self, _id: u32) -> Option<Lead> {
        None
    }
    /// Whether row `id` is a line of text across the whole row rather than cells: its first cell
    /// takes every column's room and wraps to its full text, the row as tall as it needs (a
    /// Cleaner step, #153). Its other cells are not drawn.
    fn wraps(&self, _id: u32) -> bool {
        false
    }
    /// What row `id` stands for across [`Table::set_rows`]: rows of the old and the new rows with
    /// the same value are the same thing (a Process by PID and start time), so its selection and
    /// place carry over. By default the id itself.
    fn same(&self, id: u32) -> u64 {
        u64::from(id)
    }
}

/// A tree row's place: how deep it is, and whether it is a folder that is open (`Some(true)`),
/// closed (`Some(false)`), or neither (`None`: nothing to open).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lead {
    pub depth: u16,
    pub open: Option<bool>,
}

/// What a page does with a row beyond selecting it; each is optional, and a table without any
/// behaves as before.
#[derive(Clone, Copy, Default)]
pub struct Hooks {
    /// A right-click (or the Menu key) on row `id`, at a point in window points: the row is
    /// selected first unless it already was; the page opens its context menu there.
    pub secondary: Option<fn(&mut State, u32, PointerPress, &mut Tx)>,
    /// A double-click on row `id`, or Enter on the cursor's row.
    pub activate: Option<fn(&mut State, u32, &mut Tx)>,
    /// A press on a tree row's chevron, or Right/Left on the cursor's closed/open folder.
    pub toggle: Option<fn(&mut State, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub col: usize,
    pub descending: bool,
}

/// Which row sits at each position, and the reverse.
pub struct Order {
    /// `rows[pos]` is the id shown at `pos`.
    pub rows: Vec<u32>,
    /// `pos_of[id]` is where row `id` is shown.
    pub pos_of: Vec<u32>,
}

impl Order {
    pub fn identity(len: usize) -> Order {
        Order::new((0..len as u32).collect())
    }

    pub fn new(rows: Vec<u32>) -> Order {
        let mut pos_of = vec![0u32; rows.len()];
        for (pos, &id) in rows.iter().enumerate() {
            pos_of[id as usize] = pos as u32;
        }
        Order { rows, pos_of }
    }
}

/// A table's state: its rows, their order, the selection, the sort, and the rows in view.
pub struct Table {
    /// Prefix of every key the table draws; unique in the window.
    key: &'static str,
    columns: &'static [Column],
    rows: Arc<dyn Rows>,
    order: Arc<Order>,
    sel: Selection,
    sort: Option<Sort>,
    /// A sort running off the UI thread, and where it hands its result.
    sorting: Option<Sort>,
    sorted: Arc<Mutex<Option<(Sort, Order)>>>,
    /// Bumped by [`Table::set_rows`]: drawn rows' text depends on it, so new rows never show
    /// the old rows' cells.
    generation: u32,
    /// Text cells a frame may shape ([`Table::budget`]).
    per_frame: usize,
    /// A header clicked while a sort ran: sorted by once that one is shown.
    queued: Option<usize>,
    /// The rows in view, as Rune last reported them.
    visible: Range<usize>,
    /// The id this table last put in the Inspector; when the Inspector shows something else
    /// (Esc cleared it), the selection goes too.
    shown: Option<String>,
    /// Cells the current frame may still shape; [`poll`] refills it.
    budget: Cell<usize>,
    /// Positions built as placeholders this frame, built in full on the next.
    deferred: RefCell<Vec<usize>>,
    /// Whether [`view`] has drawn the table: its first frame shapes the default budget.
    drawn: Cell<bool>,
    hooks: Hooks,
}

impl Table {
    pub fn new(key: &'static str, columns: &'static [Column], rows: Arc<dyn Rows>) -> Table {
        let len = rows.len();
        Table {
            key,
            columns,
            rows,
            order: Arc::new(Order::identity(len)),
            sel: Selection::new(len),
            sort: None,
            sorting: None,
            sorted: Arc::default(),
            generation: 0,
            per_frame: CELLS_PER_FRAME,
            queued: None,
            visible: 0..0,
            shown: None,
            budget: Cell::new(cells_per_frame(CELLS_PER_FRAME)),
            deferred: RefCell::new(Vec::new()),
            drawn: Cell::new(false),
            hooks: Hooks::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.order.rows.len()
    }

    // For the pages that list (Waves 5-7); the tests use it now.
    #[allow(dead_code)]
    pub fn selection(&self) -> &Selection {
        &self.sel
    }

    // For the pages that list (Waves 5-7); the tests use it now.
    #[allow(dead_code)]
    pub fn sort(&self) -> Option<Sort> {
        self.sort
    }

    /// The ids of the selected rows, in display order.
    // For the pages that list (Waves 5-7); the tests use it now.
    #[allow(dead_code)]
    pub fn selected_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.order.rows.iter().copied().filter(|&id| self.sel.is_selected(id))
    }

    fn scroll_key(&self) -> String {
        format!("{}/scroll", self.key)
    }

    fn row_key(&self, pos: usize) -> String {
        format!("{}/r{pos}", self.key)
    }

    /// A row's memo id; the trailing `.` keeps `m12.` from prefixing `m123.` in
    /// `invalidate_memos_by_prefix`.
    fn memo_key(&self, pos: usize) -> String {
        format!("{}/m{pos}.", self.key)
    }

    /// Text cells a frame may shape, for a table whose rows all change at once and often (a
    /// live list): its whole viewport comes in one frame instead of over several placeholder
    /// frames. Keep `cells` near the cells of one viewport. The table's first frame still
    /// shapes the default budget: it is also the frame that builds the page around the table
    /// (#146), so the rest of the viewport comes on the next.
    pub fn budget(mut self, cells: usize) -> Table {
        self.per_frame = cells;
        self
    }

    /// Sorts by `col`, flipping the direction when it is already the sort, on a thread of its
    /// own; the rows keep scrolling meanwhile and [`poll`] shows the result.
    pub fn start_sort(&mut self, col: usize) {
        if self.sorting.is_some() {
            self.queued = Some(col);
            return;
        }
        self.sort_by(Sort {
            col,
            descending: self.sort.is_some_and(|o| o.col == col && !o.descending),
        });
    }

    /// Sorts by `by` on a thread of its own (a page's first sort, say); [`poll`] shows it. A
    /// headless run (`--snap` draws one frame) sorts at once.
    pub fn sort_by(&mut self, by: Sort) {
        if rune::is_headless() {
            let order = Order::new(self.rows.sorted(by.col, by.descending));
            self.apply_sort(by, order);
            return;
        }
        self.sorting = Some(by);
        let (rows, out) = (self.rows.clone(), self.sorted.clone());
        let sort = move || {
            let order = Order::new(rows.sorted(by.col, by.descending));
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((by, order));
            wake();
        };
        if thread::Builder::new().name("ve-table-sort".into()).spawn(sort).is_err() {
            self.sorting = None;
        }
    }

    /// Shows `rows` in place of the table's rows (a live list's next reading): rows that are
    /// [`Rows::same`] as shown ones keep their place and their selection, new ones go last, and
    /// the table's sort runs again over them off the UI thread. Drawn rows show the new text.
    pub fn set_rows(&mut self, rows: Arc<dyn Rows>) {
        let len = rows.len();
        let new_id: HashMap<u64, u32> = (0..len as u32).map(|id| (rows.same(id), id)).collect();
        let carried = |old: u32| new_id.get(&self.rows.same(old)).copied();
        let mut placed = vec![false; len];
        let mut ids = Vec::with_capacity(len);
        for id in self.order.rows.iter().filter_map(|&old| carried(old)) {
            if !std::mem::replace(&mut placed[id as usize], true) {
                ids.push(id);
            }
        }
        ids.extend((0..len as u32).filter(|&id| !placed[id as usize]));
        let order = Order::new(ids);
        let at = |pos: Option<usize>| {
            let old = self.order.rows.get(pos?)?;
            Some(order.pos_of[carried(*old)? as usize] as usize)
        };
        let sel = Selection::carried(
            len,
            self.selected_ids().filter_map(carried),
            at(self.sel.anchor()),
            at(self.sel.cursor()),
        );
        self.sel = sel;
        self.rows = rows;
        self.order = Arc::new(order);
        self.generation = self.generation.wrapping_add(1);
        // A sort still running is of the old rows: its result goes to a slot nobody reads.
        self.sorted = Arc::default();
        if let Some(by) = self.sorting.take().or(self.sort) {
            self.sort_by(by);
        }
        wake();
    }

    /// A finished sort: show it, keeping the cursor on its row.
    fn apply_sort(&mut self, by: Sort, order: Order) {
        self.sel.reorder(&order, &self.order);
        let old = std::mem::replace(&mut self.order, Arc::new(order));
        // Freeing a large order is not the frame's work (unless no thread can be had).
        let _ = thread::Builder::new().name("ve-table-free".into()).spawn(move || drop(old));
        self.sort = Some(by);
        self.sorting = None;
        if let Some(col) = self.queued.take() {
            self.start_sort(col);
        }
    }

    /// Clears the selection, as Esc does.
    pub fn clear(&mut self) {
        self.sel.clear();
        self.shown = None;
    }

    /// The table with `hooks` for its rows.
    pub fn with_hooks(mut self, hooks: Hooks) -> Table {
        self.hooks = hooks;
        self
    }

    /// Shows the rows as already ordered by `by` (a page that built them in that order), so the
    /// header draws its arrow without sorting again.
    pub fn mark_sorted(&mut self, by: Sort) {
        self.sort = Some(by);
    }

    /// Selects `ids` (those still in the table), with the cursor on `cursor` when given and
    /// selected: how a page keeps its selection across new rows. Returns the cursor's row key.
    pub fn select_ids(&mut self, ids: impl IntoIterator<Item = u32>, cursor: Option<u32>) -> Option<String> {
        self.sel.clear();
        let len = self.len() as u32;
        for id in ids.into_iter().filter(|&id| id < len) {
            self.sel.toggle(&self.order, self.order.pos_of[id as usize] as usize);
        }
        let pos = cursor
            .filter(|&id| id < len && self.sel.is_selected(id))
            .map(|id| self.order.pos_of[id as usize] as usize)?;
        self.sel.move_cursor(pos);
        Some(self.row_key(pos))
    }

    /// The id of the cursor's row.
    pub fn cursor_id(&self) -> Option<u32> {
        self.sel.cursor().and_then(|pos| self.order.rows.get(pos).copied())
    }
}

static WAKER: OnceLock<Waker> = OnceLock::new();

/// `AppSpec::setup` (through `hooks`): keeps the waker sorts and deferred rows use.
pub fn setup(waker: Waker) {
    let _ = WAKER.set(waker);
}

/// Asks the window for a frame, once `setup` has handed over the waker.
fn wake() {
    if let Some(wake) = WAKER.get() {
        wake();
    }
}

/// `AppSpec::poll` (through `hooks`), at the start of every frame, for every table: refills the
/// budget, has last frame's placeholders built in full, shows a finished sort, and drops the
/// selection when the Inspector no longer shows it. Returns whether the view must run again.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let inspected = s.selection.as_ref().map(|x| x.id.clone());
    let mut changed = false;
    for get in TABLES {
        let Some(t) = get(s) else { continue };
        // A raised budget starts once the table has drawn a frame ([`Table::budget`]).
        let per_frame = if t.drawn.get() { t.per_frame } else { CELLS_PER_FRAME };
        t.budget.set(cells_per_frame(per_frame));
        let deferred = std::mem::take(t.deferred.get_mut());
        for &pos in &deferred {
            tx.invalidate_memos_by_prefix(t.memo_key(pos));
        }
        changed |= !deferred.is_empty();
        let done = t.sorted.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some((by, order)) = done {
            t.apply_sort(by, order);
            changed = true;
        }
        if t.shown.is_some() && t.shown != inspected {
            t.clear();
            changed = true;
        }
    }
    changed
}

/// Runs `f` on the table `get_mut` reaches, then puts its cursor row in the Inspector.
fn change<R>(s: &mut State, get_mut: GetMut, f: impl FnOnce(&mut Table) -> R) -> Option<R> {
    let mut inspected = s.selection.take();
    let out = get_mut(s).map(|t| {
        let out = f(t);
        t.inspect(&mut inspected);
        out
    });
    s.selection = inspected;
    out
}

/// Puts the cursor row of the table `get_mut` reaches in the Inspector, as a click would: for a
/// page that selected rows itself ([`Table::select_ids`]).
pub fn inspect_cursor(s: &mut State, get_mut: GetMut) {
    change(s, get_mut, |_| ());
}

/// A row's [`Hooks`]: the right-click selects it (unless it already is) and hands it to the
/// page; a double-click activates it.
fn row_hooks(hooks: Hooks, mut r: El, id: u32, key: &'static str, get_mut: GetMut) -> El {
    if let Some(secondary) = hooks.secondary {
        r = r.on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            change(s, get_mut, |t| {
                if !t.sel.is_selected(id) {
                    t.click(id, Mods::default());
                }
            });
            tx.focus(key, false);
            secondary(s, id, at, tx);
        });
    }
    if let Some(activate) = hooks.activate {
        r = r.on_double_press(move |s: &mut State, tx: &mut Tx| activate(s, id, tx));
    }
    r
}

/// A key the table's own keys left: Enter activates the cursor's row, Right opens its closed
/// folder and Left closes its open one.
fn hook_key(s: &mut State, get_mut: GetMut, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(t) = get_mut(s) else { return false };
    let (hooks, Some(id)) = (t.hooks, t.cursor_id().filter(|&id| t.sel.is_selected(id))) else {
        return false;
    };
    let open = t.rows.lead(id).and_then(|l| l.open);
    match (&ev.key, hooks.activate, hooks.toggle) {
        (Key::Enter, Some(activate), _) => activate(s, id, tx),
        (Key::Right, _, Some(toggle)) if open == Some(false) => toggle(s, id),
        (Key::Left, _, Some(toggle)) if open == Some(true) => toggle(s, id),
        _ => return false,
    }
    true
}

impl Table {
    /// Puts the cursor row in the Inspector while it is selected; clears what this table put
    /// there otherwise.
    fn inspect(&mut self, inspector: &mut Option<Inspected>) {
        let one = self
            .sel
            .shown_cursor()
            .map(|pos| self.order.rows[pos])
            .filter(|&id| self.sel.is_selected(id));
        match one {
            Some(id) => {
                let x = self.rows.inspect(id);
                self.shown = Some(x.id.clone());
                *inspector = Some(x);
            }
            None if self.shown.is_some() => {
                self.shown = None;
                *inspector = None;
            }
            None => {}
        }
    }

    /// A click on row `id`: plain selects it alone, Ctrl toggles it, Shift selects the range.
    fn click(&mut self, id: u32, mods: Mods) {
        let pos = self.order.pos_of[id as usize] as usize;
        if mods.shift {
            self.sel.extend_to(&self.order, pos, mods.cmd);
        } else if mods.cmd {
            self.sel.toggle(&self.order, pos);
        } else {
            self.sel.select_only(&self.order, pos);
        }
    }

    /// A key while the table has focus. Returns the position to bring into view, or whether the
    /// key was the table's.
    fn key(&mut self, ev: &KeyEvent) -> KeyResult {
        let len = self.len();
        let last = len.saturating_sub(1);
        let at = self.sel.cursor();
        let page = self.visible.len().max(1);
        let target = match &ev.key {
            Key::Down => at.map_or(0, |p| (p + 1).min(last)),
            Key::Up => at.map_or(0, |p| p.saturating_sub(1)),
            Key::PageDown => at.map_or(0, |p| (p + page).min(last)),
            Key::PageUp => at.map_or(0, |p| p.saturating_sub(page)),
            Key::Home => 0,
            Key::End => last,
            // The window takes Esc first while the Inspector shows a row (`keys::capture`); this
            // clears rows picked with Ctrl that left the Inspector empty.
            Key::Escape if self.sel.count() > 0 => {
                self.sel.clear();
                return KeyResult::Changed;
            }
            Key::Text(t) if ev.mods.cmd && t.eq_ignore_ascii_case("a") => {
                self.sel.select_all();
                return KeyResult::Changed;
            }
            Key::Text(t) if t == " " && ev.mods.cmd => {
                if let Some(p) = at {
                    self.sel.toggle(&self.order, p);
                }
                return KeyResult::Changed;
            }
            _ => return KeyResult::Ignored,
        };
        if len == 0 {
            return KeyResult::Ignored;
        }
        if ev.mods.shift {
            self.sel.extend_to(&self.order, target, ev.mods.cmd);
        } else if ev.mods.cmd {
            self.sel.move_cursor(target);
        } else {
            self.sel.select_only(&self.order, target);
        }
        KeyResult::Moved(target)
    }
}

enum KeyResult {
    Ignored,
    Changed,
    Moved(usize),
}

impl KeyResult {
    fn with(self, row: Option<String>) -> (KeyResult, Option<String>) {
        (self, row)
    }
}

/// The table, filling the height it is given: the header and count line, then the rows.
/// `get`/`get_mut` reach it in the window's state; draw it only while `get` returns it.
pub fn view(s: &State, get: Get, get_mut: GetMut, p: &Palette) -> El {
    let Some(t) = get(s) else {
        return el();
    };
    t.drawn.set(true);
    let key = t.key;
    let pal = *p;
    let rows = col()
        .key(format!("{key}/rows"))
        .w_full()
        .growth(GrowthSpec::default())
        // Keys are positions, so a sort changes no key and never rekeys the rows: the mounted
        // rows rebuild with the rows now at their positions.
        .virtual_rows_version(0u8)
        // No rows beyond the viewport (the default is two viewports either side): a jump or a
        // sort builds one viewport of rows, never five (#83, #138).
        .virtual_overscan(0.0, 0.0)
        // Bookkeeping only (Page Up/Down's step): a scroll must not run the view again.
        .on_visible_rows(move |s: &mut State, r| {
            if let Some(t) = get_mut(s) {
                t.visible = r;
            }
            false
        })
        .virtual_rows(
            t.len(),
            theme::ROW_H,
            move |s: &State, i| Cow::Owned(get(s).map_or_else(String::new, |t| t.row_key(i))),
            move |s: &State, i| get(s).map_or_else(el, |t| build_row(t, i, get_mut, &pal)),
        );
    let list = col()
        .key(t.scroll_key())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(rows);
    col()
        .key(key)
        .role("grid")
        .label(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(theme::INNER)
        // The rows show the cursor and selection themselves; a ring around the whole table on
        // the first key after a click is what #112 was.
        .focusable(true)
        .no_focus_ring()
        .on_key(move |s: &mut State, ev: &KeyEvent, tx: &mut Tx| {
            let result = change(s, get_mut, |t| match t.key(ev) {
                KeyResult::Moved(pos) => KeyResult::Moved(pos).with(Some(t.row_key(pos))),
                other => other.with(None),
            });
            match result {
                Some((KeyResult::Ignored, _)) | None => hook_key(s, get_mut, ev, tx),
                Some((_, into_view)) => {
                    if let Some(row) = into_view {
                        tx.scroll_into_view(row);
                    }
                    true
                }
            }
        })
        .child(summary(t, p))
        .child(
            col()
                .key(format!("{key}/frame"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(theme::RADIUS_CARD)
                .border(1.0, p.border)
                .fill(p.surface)
                .clip_rounded(theme::RADIUS_CARD)
                .child(header(t, get_mut, p))
                .child(list),
        )
}

/// The line above the table: how many rows, which one the cursor is on, how many are
/// selected, and the jump to the top.
fn summary(t: &Table, p: &Palette) -> El {
    let len = t.len();
    let mut words = format!("{} {}", count(len), if len == 1 { "row" } else { "rows" });
    if let Some(pos) = t.sel.shown_cursor() {
        words.push_str(&format!(" · row {}", count(pos + 1)));
    }
    if t.sel.count() > 1 {
        words.push_str(&format!(" · {} selected", count(t.sel.count())));
    }
    if t.sorting.is_some() {
        words.push_str(" · Sorting…");
    }
    let mut line = row()
        .key(format!("{}/summary", t.key))
        .w_full()
        .h(theme::CONTROL_H_SMALL)
        .center_y()
        .gap(theme::GAP)
        .child(
            text(words)
                .key(format!("{}/count", t.key))
                .font(theme::SMALL)
                .color(p.muted)
                .grow(1.0),
        );
    if len > 0 {
        let scroll = t.scroll_key();
        line = line.child(widgets::button(
            &format!("{}/top", t.key),
            "Back to top",
            widgets::Kind::Ghost,
            false,
            p,
            move |_: &mut State, tx: &mut Tx| tx.scroll_to_y(scroll.clone(), 0.0),
        ));
    }
    line
}

fn header(t: &Table, get_mut: GetMut, p: &Palette) -> El {
    let mut h = row()
        .key(format!("{}/header", t.key))
        .w_full()
        .h(theme::CONTROL_H)
        .px(theme::GAP)
        .gap(theme::GAP)
        .center_y()
        .fill(p.ground)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border);
    for (i, c) in t.columns.iter().enumerate() {
        let arrow = match t.sort {
            Some(o) if o.col == i => {
                if o.descending {
                    " ↓"
                } else {
                    " ↑"
                }
            }
            _ => "",
        };
        let label = format!("{}{arrow}", c.title);
        let mut cell = row()
            .key(format!("{}/sort/{i}", t.key))
            .role("button")
            .label(label.as_str())
            .h_full()
            .center_y()
            .child(
                text(label.as_str())
                    .font(theme::SMALL)
                    .color(if arrow.is_empty() { p.muted } else { p.text }),
            )
            .on_press(move |s: &mut State| {
                if let Some(t) = get_mut(s) {
                    t.start_sort(i);
                }
            });
        cell = sized(cell, c);
        h = h.child(cell);
    }
    h
}

/// Gives a header or row cell its column's width and alignment.
fn sized(cell: El, c: &Column) -> El {
    let cell = match c.width {
        Some(w) => cell.w(w),
        None => cell.grow(1.0).min_w(0.0),
    };
    if c.end { cell.justify_end() } else { cell }
}

fn build_row(t: &Table, pos: usize, get_mut: GetMut, p: &Palette) -> El {
    let id = t.order.rows[pos];
    let selected = t.sel.is_selected(id);
    let cursor = t.sel.shown_cursor() == Some(pos);
    let key = t.key;
    // A row rebuilds only when what it shows changes; its text has a memo of its own on the id,
    // so a selection or cursor change keeps it shaped.
    memo(t.memo_key(pos), (id, t.generation, selected, cursor, p.dark), || {
        let r = row().key(t.row_key(pos)).w_full();
        // A wrapping row grows past the row height; the rows' growth measures it.
        let r = if t.rows.wraps(id) {
            r.min_h(theme::ROW_H).py(theme::INNER)
        } else {
            r.h(theme::ROW_H)
        };
        let mut r = r
            .px(theme::GAP)
            .gap(theme::GAP)
            .center_y()
            .border_sides([0.0, 0.0, 1.0, 0.0], p.rule)
            .child(memo(format!("{}t", t.memo_key(pos)), (id, t.generation, p.dark), || {
                row_cells(t, pos, id, p)
            }))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let mods = tx.mods();
                change(s, get_mut, |t| t.click(id, mods));
                // Keys go to the table; it draws no ring (#112).
                tx.focus(key, false);
            })
            .focusable(false);
        r = row_hooks(t.hooks, r, id, key, get_mut);
        r = if selected { r.fill(p.active) } else { r.hover(p.raised) };
        if cursor {
            r = r.border(1.0, p.muted);
        }
        r
    })
}

/// A row's cells. Past the frame's budget it is a placeholder without text instead, which
/// [`poll`] has built in full on the next frame.
fn row_cells(t: &Table, pos: usize, id: u32, p: &Palette) -> El {
    let cells = row().grow(1.0).min_w(0.0).h_full().gap(theme::GAP).center_y();
    let left = t.budget.get();
    let cost = t.columns.len();
    if left < cost {
        // A `memo` builds once per commit, so each placeholder counts once.
        let mut deferred = t.deferred.borrow_mut();
        if deferred.is_empty() {
            wake();
        }
        deferred.push(pos);
        return cells;
    }
    t.budget.set(left - cost);
    if t.rows.wraps(id) {
        let words = text(t.rows.cell(id, 0).into_owned()).font(theme::BODY).color(p.text).wrap();
        let words = match t.rows.lead(id) {
            Some(lead) => lead_cell(format!("{}/toggle/{id}", t.key), lead, id, t.hooks.toggle, words, p),
            None => words.grow(1.0).min_w(0.0),
        };
        return cells.child(words.grow(1.0).min_w(0.0));
    }
    t.columns.iter().enumerate().fold(cells, |cells, (i, c)| {
        let words = text(t.rows.cell(id, i).into_owned())
            .font(theme::BODY)
            .color(if i == 0 { p.text } else { p.muted })
            .single_line()
            .truncate();
        let words = match (i, t.rows.lead(id)) {
            (0, Some(lead)) => lead_cell(format!("{}/toggle/{id}", t.key), lead, id, t.hooks.toggle, words, p),
            _ => words,
        };
        if !c.end {
            return cells.child(sized(words, c));
        }
        // Rune's text has no end alignment of its own: a row pushes it to the cell's end.
        let words = row().w_full().justify_end().child(words);
        if !c.bar {
            return cells.child(sized(words, c));
        }
        let w = c.width.unwrap_or(0.0);
        let fill = (t.rows.bar(id).clamp(0.0, 1.0) * w).max(1.0);
        let track = el()
            .w(w)
            .h(theme::TIGHT)
            .radius(theme::TIGHT / 2.0)
            .fill(p.raised)
            .child(el().w(fill).h(theme::TIGHT).radius(theme::TIGHT / 2.0).fill(p.accent));
        cells.child(col().w(w).gap(theme::TIGHT).child(words).child(track))
    })
}

/// Steps a tree row's Name is indented by, per level of depth.
const INDENT: f32 = 16.0;

/// How far a row `depth` levels deep is indented: [`INDENT`] a level for the first three, then a
/// quarter of that a level, at most twelve more, so a deep row keeps room for its name (#152).
fn indent(depth: u16) -> f32 {
    let d = f32::from(depth);
    INDENT * d.min(3.0) + INDENT / 4.0 * (d - 3.0).clamp(0.0, 12.0)
}

/// A tree row's Name cell: indented by its depth, a chevron for a folder (pressing it runs
/// `toggle`), then the name.
fn lead_cell(key: String, lead: Lead, id: u32, toggle: Option<fn(&mut State, u32)>, words: El, p: &Palette) -> El {
    let glyph = match lead.open {
        Some(true) => "▾",
        Some(false) => "▸",
        None => "",
    };
    let mut chevron = row()
        .key(key)
        .w(INDENT)
        .h_full()
        .center()
        .child(text(glyph).font(theme::SMALL).color(p.muted).a11y_hidden());
    if let (Some(toggle), Some(open)) = (toggle, lead.open) {
        chevron = chevron
            .role("button")
            .label(if open { "Close folder" } else { "Open folder" })
            .on_press(move |s: &mut State| toggle(s, id));
    }
    row()
        .min_w(0.0)
        .h_full()
        .center_y()
        .pl(indent(lead.depth))
        .gap(theme::TIGHT)
        .child(chevron)
        // The name takes the room the indent and chevron leave; with only `shrink` its basis
        // went to nothing and deep rows showed no name (#152).
        .child(words.grow(1.0).min_w(0.0))
}

/// `n` with thousands separators.
pub fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests;
