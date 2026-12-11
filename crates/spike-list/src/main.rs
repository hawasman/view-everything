//! Throwaway spike (#83): a Rune virtual list (`El::virtual_rows`) over 10M rows that scrolls,
//! sorts and selects, with the keyboard and multi-select.
//!
//! `spike-list` opens the window. `spike-list --bench` drives the same view headless (no
//! window, no GPU) and prints a frame-time table for scrolling, the time each sort takes off the
//! UI thread, and the time of each selection change at 10M rows. `VE_SPIKE_ROWS` changes the row
//! count. Cutover (#105) deletes this crate.

mod bench;
mod selection;
mod table;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Instant;

use rune::tok::{self, space, type_};
use rune::{AppSpec, Cx, El, GrowthSpec, Key, KeyEvent, Mods, ScrollSpec, Tx, Waker, col, memo, row, text};

use selection::Selection;
use table::{Column, Order, Sort, Table};

pub const ROW_H: f32 = 24.0;
/// Rows a Page Up or Page Down moves: about one viewport at the window's default size (a fixed
/// count; the spike does not follow a resize).
const PAGE: usize = 32;
/// Rows a frame builds in full (text shaped). Rune costs about 0.12 to 0.2 ms per row it
/// mounts with text at an idle clock, so a frame that brings in a whole viewport (37 rows: a
/// jump, Page Down, a finished sort) would take 6.5 to 9 ms. Rows past this many are built as
/// placeholders without text and built in full on the next frames, which spreads a viewport
/// over three frames of 2 to 4 ms each.
const FULL_ROWS_PER_FRAME: usize = 16;

pub struct State {
    table: Arc<Table>,
    order: Arc<Order>,
    sel: Selection,
    sort: Option<Sort>,
    /// A sort running off the UI thread.
    sorting: Option<Sort>,
    /// How long the last sort took, in ms.
    sort_ms: Option<f64>,
    /// Rows the current frame may still build in full; `poll_rows` refills it every frame.
    budget: Cell<usize>,
    /// Positions built as placeholders this frame, built in full on the next.
    deferred: RefCell<Vec<usize>>,
}

impl State {
    pub fn new(rows: usize) -> State {
        let table = Arc::new(Table::generate(rows));
        State {
            order: Arc::new(Order::identity(rows)),
            sel: Selection::new(rows),
            table,
            sort: None,
            sorting: None,
            sort_ms: None,
            budget: Cell::new(FULL_ROWS_PER_FRAME),
            deferred: RefCell::new(Vec::new()),
        }
    }

    /// A sort that finished: show it, keeping the cursor on its row.
    pub fn apply_sort(&mut self, by: Sort, order: Order, ms: f64) {
        self.sel.reorder(&order, &self.order);
        let old = std::mem::replace(&mut self.order, Arc::new(order));
        // Freeing 80 MB of the old order is not the frame's work.
        thread::spawn(move || drop(old));
        self.sort = Some(by);
        self.sorting = None;
        self.sort_ms = Some(ms);
    }

    fn len(&self) -> usize {
        self.order.rows.len()
    }
}

fn rows_wanted() -> usize {
    std::env::var("VE_SPIKE_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000_000)
}

/// A sort's result, handed from its thread to `poll`.
type Sorted = (Sort, Order, f64);
static SORTED: Mutex<Option<Sorted>> = Mutex::new(None);
static WAKER: OnceLock<Waker> = OnceLock::new();

/// Sorts by `column`, flipping the direction when it is already the sort, on a thread of its
/// own; the list keeps scrolling meanwhile.
fn start_sort(s: &mut State, column: Column) {
    if s.sorting.is_some() {
        return;
    }
    let descending = s.sort.is_some_and(|o| o.column == column && !o.descending);
    let by = Sort { column, descending };
    s.sorting = Some(by);
    let table = s.table.clone();
    thread::Builder::new()
        .name("spike-sort".into())
        .spawn(move || {
            let start = Instant::now();
            // A quarter of the cores, at the lowest priority, so the UI thread keeps its core and its
            // memory bandwidth while the list scrolls.
            let threads = thread::available_parallelism().map_or(1, |n| (n.get() / 4).max(1));
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .start_handler(|_| lower_priority())
                .build()
                .expect("sort pool");
            let order = pool.install(|| table.sorted(by));
            let ms = start.elapsed().as_secs_f64() * 1e3;
            *SORTED.lock().unwrap() = Some((by, order, ms));
            wake();
        })
        .expect("spawn sort thread");
}

/// Makes the calling thread the scheduler's last choice.
fn lower_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: setpriority on this thread's own id changes only its nice value.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 19);
    }
}

fn setup(_: &mut State, waker: Waker) {
    let _ = WAKER.set(waker);
}

fn poll(s: &mut State, _: f64, tx: &mut Tx) -> bool {
    let rows = poll_rows(s, 0.0, tx);
    let Some((by, order, ms)) = SORTED.lock().unwrap().take() else {
        return rows;
    };
    s.apply_sort(by, order, ms);
    true
}

/// Refills the frame's budget of full rows and has the rows built as placeholders last frame
/// built again, in full as far as the budget goes.
pub fn poll_rows(s: &mut State, _: f64, tx: &mut Tx) -> bool {
    s.budget.set(FULL_ROWS_PER_FRAME);
    let deferred = std::mem::take(s.deferred.get_mut());
    for &pos in &deferred {
        tx.invalidate_memos_by_prefix(memo_key(pos));
    }
    !deferred.is_empty()
}

/// A row's memo id; the trailing `.` keeps `m12.` from prefixing `m123.` in
/// `invalidate_memos_by_prefix`.
fn memo_key(pos: usize) -> String {
    format!("m{pos}.")
}

/// The memo id of a row's text: under its row's `memo_key`, so evicting the row evicts it too.
fn text_memo_key(pos: usize) -> String {
    format!("m{pos}.t")
}

/// Asks the window for a frame, once `setup` has handed over the waker.
fn wake() {
    if let Some(wake) = WAKER.get() {
        wake();
    }
}

fn row_key(pos: usize) -> String {
    format!("r{pos}")
}

/// Moves the cursor to `pos` and keeps it in view: Shift extends the selection to it, Ctrl
/// leaves the selection alone (Ctrl+Space then toggles the row), a plain key selects it alone.
fn move_to(s: &mut State, pos: usize, mods: Mods, tx: &mut Tx) {
    if mods.shift {
        s.sel.extend_to(&s.order, pos, mods.cmd);
    } else if mods.cmd {
        s.sel.move_cursor(pos);
    } else {
        s.sel.select_only(&s.order, pos);
    }
    tx.scroll_into_view(row_key(pos));
}

fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let last = s.len().saturating_sub(1);
    let at = s.sel.cursor();
    let target = match &ev.key {
        Key::Down => at.map_or(0, |p| (p + 1).min(last)),
        Key::Up => at.map_or(0, |p| p.saturating_sub(1)),
        Key::PageDown => at.map_or(0, |p| (p + PAGE).min(last)),
        Key::PageUp => at.map_or(0, |p| p.saturating_sub(PAGE)),
        Key::Home => 0,
        Key::End => last,
        Key::Escape => {
            s.sel.clear();
            return true;
        }
        Key::Text(t) if ev.mods.cmd && t.eq_ignore_ascii_case("a") => {
            s.sel.select_all();
            return true;
        }
        Key::Text(t) if t == " " && ev.mods.cmd => {
            if let Some(p) = at {
                s.sel.toggle(&s.order, p);
            }
            return true;
        }
        _ => return false,
    };
    if s.len() == 0 {
        return false;
    }
    move_to(s, target, ev.mods, tx);
    true
}

/// A click on row `id`: plain selects it alone, Ctrl toggles it, Shift selects the range.
fn click(s: &mut State, id: u32, mods: Mods) {
    let pos = s.order.pos_of[id as usize] as usize;
    if mods.shift {
        s.sel.extend_to(&s.order, pos, mods.cmd);
    } else if mods.cmd {
        s.sel.toggle(&s.order, pos);
    } else {
        s.sel.select_only(&s.order, pos);
    }
}

fn size_label(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

fn count(n: usize) -> String {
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

fn build_row(s: &State, pos: usize, t: &tok::Theme) -> El {
    let id = s.order.rows[pos];
    let selected = s.sel.is_selected(id);
    let cursor = s.sel.cursor() == Some(pos);
    // A row rebuilds only when what it shows changes, not on every commit of the view; its text
    // has a memo of its own on the row's id, so a selection or cursor change keeps it shaped.
    memo(memo_key(pos), (id, selected, cursor), || {
        let mut r = row()
            .w_full()
            .h(ROW_H)
            .px(space::S3)
            .items_center()
            .child(memo(text_memo_key(pos), id, || row_text(s, pos, id, t)))
            .on_press(move |s: &mut State, tx: &mut Tx| click(s, id, tx.mods()));
        if selected {
            r = r.fill(t.press);
        }
        if cursor {
            r = r.border(1.0, t.indicator);
        }
        r
    })
}

/// A row's name and size. Past the frame's budget it is a placeholder without text instead,
/// which `poll_rows` has built in full on the next frame.
fn row_text(s: &State, pos: usize, id: u32, t: &tok::Theme) -> El {
    let cell = row().grow(1.0).gap(space::S3).items_center();
    let left = s.budget.get();
    if left == 0 {
        // Built from the view: a `memo` builds once per commit, so each placeholder counts once.
        let mut deferred = s.deferred.borrow_mut();
        if deferred.is_empty() {
            wake();
        }
        deferred.push(pos);
        return cell;
    }
    s.budget.set(left - 1);
    cell.child(text(s.table.name(id)).font(type_::BODY).color(t.text).grow(1.0))
        .child(text(size_label(s.table.size(id))).font(type_::BODY).color(t.text_secondary))
}

fn header_button(label: &str, column: Column, s: &State, t: &tok::Theme) -> El {
    let arrow = match s.sort {
        Some(o) if o.column == column => {
            if o.descending {
                " ↓"
            } else {
                " ↑"
            }
        }
        _ => "",
    };
    text(format!("{label}{arrow}"))
        .key(format!("sort/{label}"))
        .font(type_::LABEL)
        .color(t.text_secondary)
        .on_press(move |s: &mut State| start_sort(s, column))
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(cx.system_dark());
    let sort_note = match (s.sorting, s.sort_ms) {
        (Some(_), _) => "Sorting…".to_string(),
        (None, Some(ms)) => format!("sorted in {ms:.0} ms"),
        (None, None) => "unsorted".to_string(),
    };
    let status = format!("{} Entries · {} selected · {sort_note}", count(s.len()), count(s.sel.count()));
    let header = row()
        .key("header")
        .w_full()
        .px(space::S3)
        .gap(space::S3)
        .child(header_button("Name", Column::Name, s, &t).grow(1.0))
        .child(header_button("Size", Column::Size, s, &t));
    let list = col()
        .key("scroll")
        .w_full()
        .grow(1.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(
            col()
                .key("rows")
                .w_full()
                .growth(GrowthSpec::default())
                // Keys are positions, so a sort changes no key and never rekeys 10M rows: the
                // mounted rows rebuild with the rows now at their positions.
                .virtual_rows_version(0u8)
                // No rows mounted beyond the viewport (the default is two viewports either side):
                // each frame builds only the rows that come into view, so a jump, a sort or a
                // scrollbar drag builds one viewport of rows, never three or five.
                .virtual_overscan(0.0, 0.0)
                .virtual_rows(
                    s.len(),
                    ROW_H,
                    |_: &State, i| Cow::Owned(row_key(i)),
                    move |s: &State, i| build_row(s, i, &t),
                ),
        );
    col()
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(text(status).key("status").font(type_::BODY).color(t.text).padding(space::S3))
        .child(header)
        .child(list)
}

fn main() {
    if std::env::args().any(|a| a == "--bench") {
        bench::run(rows_wanted());
        return;
    }
    rune::run(AppSpec::<State> {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("View Everything (list spike)", (1440.0, 900.0), || State::new(rows_wanted()), view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn runtime(rows: usize) -> Runtime<State> {
        let mut rt = Runtime::new(
            State::new(rows),
            view,
            (800.0, 600.0),
            Env {
                system_dark: false,
                scale: 1.0,
            },
        );
        rt.on_key = Some(on_key);
        rt.poll = Some(poll);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn keys_move_and_extend_the_selection() {
        let mut rt = runtime(10_000);
        rt.key(KeyEvent::from(Key::Down));
        rt.frame(0.016);
        rt.key(KeyEvent {
            key: Key::End,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.016);
        assert_eq!(rt.state.sel.count(), 10_000);
        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.016);
        assert_eq!(rt.state.sel.count(), 9_999);
        assert!(rt.a11y_json().contains("9,999 selected"));
    }

    #[test]
    fn a_jump_shows_every_row_in_full_within_three_frames() {
        let mut rt = runtime(10_000);
        rt.key(KeyEvent::from(Key::End));
        rt.frame(0.016);
        // The 600 px viewport holds about 22 rows, more than one frame builds in full.
        let named = |rt: &mut Runtime<State>| {
            let tree = rt.a11y_json();
            (10_000 - 20..10_000).filter(|&id| tree.contains(rt.state.table.name(id))).count()
        };
        assert!(named(&mut rt) < 20);
        rt.frame(0.032);
        rt.frame(0.048);
        assert_eq!(named(&mut rt), 20);
    }

    #[test]
    fn ctrl_keys_pick_rows_apart() {
        let mut rt = runtime(1000);
        let ctrl = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        rt.key(KeyEvent::from(Key::Down));
        rt.frame(0.016);
        for _ in 0..3 {
            rt.key(KeyEvent {
                key: Key::Down,
                mods: ctrl,
            });
            rt.frame(0.016);
        }
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: ctrl,
        });
        rt.frame(0.016);
        let s = &rt.state;
        assert_eq!(s.sel.count(), 2);
        assert!(s.sel.is_selected(s.order.rows[0]) && s.sel.is_selected(s.order.rows[3]));
    }

    #[test]
    fn a_click_selects_its_row_alone() {
        let mut rt = runtime(1000);
        rt.click("r2");
        rt.frame(0.016);
        assert_eq!(rt.state.sel.cursor(), Some(2));
        assert_eq!(rt.state.sel.count(), 1);
    }

    #[test]
    fn a_finished_sort_shows_the_rows_in_order() {
        let mut rt = runtime(1000);
        let by = Sort {
            column: Column::Size,
            descending: true,
        };
        let order = rt.state.table.sorted(by);
        let top = rt.state.table.name(order.rows[0]).to_string();
        rt.state.apply_sort(by, order, 1.0);
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.a11y_json().contains(&top), "{top}");
        assert!(rt.a11y_json().contains("Size ↓"));
    }
}
