//! The Cleaner: the Cleanables the Engine's Cleaner found (`ve_engine::cleaner`, #77), one tab
//! per group (and Admin only) on the shared table, narrowed by a filter in the Query language,
//! reviewed as a Cleanup Plan whose rows open to the exact steps of Clean, and removed
//! permanently by Clean, or by Clean as admin for what the user does not own (ADR-0008). The
//! output of the last Clean's commands stays on the page. What it shows is read off the UI thread
//! ([`model`]).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use rune::{Cx, El, TextEdit, Tx, col, el, row, text};
use ve_core::{CategoryMap, Query, QueryContext};
use ve_engine::cleaner::rules::{CAN_ELEVATE, Cleanable, CommandReport, Group, Outcome, admin_command};
use ve_engine::cleaner::{self, Ages, Planned};
use ve_engine::format::{count, counted, size};
use ve_engine::ui::Page;

use super::{PageDef, RailGroup};
use crate::controls;
use crate::state::State;
use crate::table::{self, Table};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind as Button, caption};

mod model;

pub use model::start;
use model::{CleanRows, Look, Share, Tab};

pub const PAGE: PageDef = PageDef {
    page: Page::Cleaner,
    title: "Cleaner",
    rail: None,
    group: Some(RailGroup::Files),
    has_query: false,
    foot: false,
    shown: super::always,
    view,
    lane: None,
    facts: Some(facts),
};

/// What the Inspector says of the Cleanable in it: its rule, when it was last used, its size,
/// whether it is in the Cleanup Plan, and every step of what Clean does with it, unshortened.
fn facts(s: &State) -> Vec<(String, String)> {
    let st = &s.cleaner;
    let (Some(rows), Some(id)) = (&st.rows, st.table.as_ref().and_then(Table::cursor_id)) else {
        return Vec::new();
    };
    let c = rows.get(id);
    let in_plan = if rows.admin && c.rule.is_command() {
        "No: a command rule is not run with admin rights"
    } else if rows.is_ticked(id) {
        "Yes"
    } else {
        "No"
    };
    vec![
        ("Cleanup Rule".to_owned(), model::by(c)),
        ("Last used".to_owned(), model::last_used(c, st.now)),
        ("On disk".to_owned(), size(c.on_disk)),
        ("In the Cleanup Plan".to_owned(), in_plan.to_owned()),
        (
            if rows.admin { "Clean as admin does" } else { "Clean does" }.to_owned(),
            model::steps_of(c, rows.admin, st.look.ages, st.now).join("\n"),
        ),
    ]
}

/// The table's key; its rows' memos start with it.
const TABLE: &str = "cleaner/list";
/// Rows of the Category breakdown.
const SHARES: usize = 5;
/// The breakdown's bar height and a swatch's side; the most the output of the last Clean takes.
const BAR_H: f32 = 8.0;
const SWATCH: f32 = 10.0;
const REPORT_MAX_H: f32 = 120.0;
/// The most the admin command, and the steps of a Clean, take in its dialog.
const COMMAND_MAX_H: f32 = 160.0;
/// The most the search line's status takes beside the filter.
const STATUS_MAX_W: f32 = 280.0;
const STEPS_MAX_H: f32 = 220.0;

type Key = (String, PathBuf);

/// Counted when the Cleanables or the ticks change, never in `view`.
#[derive(Default)]
struct Counts {
    /// Cleanables per group, in `Group::ALL` order.
    per_group: [usize; 3],
    /// Admin-only Cleanables the filter shows.
    admin: usize,
    /// The Cleanup Plan and its admin part: how many ticked, and their On-disk Size.
    plan: (usize, u64),
    admin_plan: (usize, u64),
}

/// The confirmation dialog that is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Clean,
    Admin,
}

impl Confirm {
    fn title(self) -> &'static str {
        match self {
            Confirm::Clean => "Clean these now?",
            Confirm::Admin => "Clean with admin rights?",
        }
    }
}

/// The Cleaner's part of the window's state.
#[derive(Default)]
pub struct CleanerState {
    look: Arc<Look>,
    /// The `Look::version` the ticks and the table were built from.
    applied: u64,
    /// Cleanables already shown, so one that appears later is pre-ticked once and a choice of
    /// the user's stays.
    known: HashSet<Key>,
    ticked: HashSet<Key>,
    admin_ticked: HashSet<Key>,
    /// The tab chosen; none yet means the first one with anything in it.
    tab: Option<Tab>,
    /// The tab the table shows.
    shown_tab: Option<Tab>,
    rows: Option<Arc<CleanRows>>,
    pub table: Option<Table>,
    counts: Counts,
    /// The breakdown covers the Cleanup Plan instead of All Cleanables.
    breakdown_plan: bool,
    plan_shares: (Vec<Share>, u64),
    categories: Option<CategoryMap>,
    confirm: Option<Confirm>,
    /// The Clean running, or last run, is the admin step.
    cleaning_admin: bool,
    /// What the last Clean did, and whether all of it went well.
    outcome: Option<(String, bool)>,
    /// What the commands of the last Clean said.
    report: Vec<CommandReport>,
    /// Why each Cleanable of the last admin step was not removed.
    admin_report: Vec<(PathBuf, String)>,
    /// Hands a finished Clean back to the window; `None` in a headless run.
    pub handle: Option<rune::AppHandle<State>>,
    /// The age limits last handed to the Cleaner from Settings.
    pushed_ages: Option<Ages>,
    /// The instant the ticks and rows were last worked out for, in Unix nanoseconds.
    now: i64,
    /// Rows open to the steps of Clean.
    open: HashSet<Key>,
    /// The filter as typed, the Query it last parsed to (none: everything), and why the text
    /// typed since does not parse.
    pub filter: TextEdit,
    query: Option<Query>,
    filter_error: Option<String>,
}

/// The user's own Cleanables in `ticked`.
fn ticked_own<'a>(look: &'a Look, ticked: &'a HashSet<Key>) -> impl Iterator<Item = &'a Cleanable> {
    look.own.iter().filter(|c| ticked.contains(&c.key()))
}

/// The admin-only Cleanables in `ticked` that can run (a command rule never runs elevated).
fn ticked_admin<'a>(look: &'a Look, ticked: &'a HashSet<Key>) -> impl Iterator<Item = &'a Cleanable> {
    look.admin.iter().filter(|c| !c.rule.is_command() && ticked.contains(&c.key()))
}

impl CleanerState {
    /// The confirmation open now, by title, as `ve ui status` reports it.
    pub fn open_dialog(&self) -> Option<&'static str> {
        self.confirm.map(Confirm::title)
    }

    /// The Cleanables the Cleanup Plan holds of the user's own.
    fn plan(&self) -> impl Iterator<Item = &Cleanable> {
        ticked_own(&self.look, &self.ticked)
    }

    /// The admin part of the Cleanup Plan.
    fn admin_plan(&self) -> impl Iterator<Item = &Cleanable> {
        ticked_admin(&self.look, &self.admin_ticked)
    }

    /// A tab per group, and Admin only when it has anything to say; each with how many the
    /// filter shows.
    fn tabs(&self) -> Vec<(Tab, usize)> {
        let mut tabs: Vec<(Tab, usize)> = Group::ALL
            .iter()
            .enumerate()
            .map(|(i, &g)| (Tab::Group(g), self.counts.per_group[i]))
            .collect();
        if !self.look.admin.is_empty() || !self.admin_report.is_empty() {
            tabs.push((Tab::Admin, self.counts.admin));
        }
        tabs
    }

    /// Whether the filter shows `c` (no filter shows everything).
    fn shown(&self, c: &Cleanable) -> bool {
        self.query.as_ref().is_none_or(|q| c.matches(q))
    }

    /// Takes a new answer of the Cleaner: pre-ticks what is new and old enough, and forgets
    /// ticks of what is gone. `now` is in nanoseconds since the Unix epoch.
    fn apply(&mut self, now: i64) {
        self.now = now;
        let ages = self.look.ages;
        for c in self.look.own.iter() {
            if self.known.insert(c.key()) && c.pre_ticked(now, ages.temp_days, ages.build_days) {
                self.ticked.insert(c.key());
            }
        }
        let present: HashSet<Key> = self.look.own.iter().map(Cleanable::key).collect();
        self.known.retain(|k| present.contains(k));
        self.ticked.retain(|k| present.contains(k));
        let admin: HashSet<Key> = self.look.admin.iter().map(Cleanable::key).collect();
        self.admin_ticked.retain(|k| admin.contains(k));
        self.open.retain(|k| present.contains(k) || admin.contains(k));
        self.applied = self.look.version;
    }

    /// Counts the groups (what the filter shows) and the Plan again, and sums the Plan's
    /// breakdown when it is shown.
    fn recount(&mut self) {
        let mut per_group = [0; 3];
        for c in self.look.own.iter().filter(|c| self.shown(c)) {
            per_group[Group::ALL.iter().position(|&g| g == c.rule.group).unwrap_or(0)] += 1;
        }
        let admin = self.look.admin.iter().filter(|c| self.shown(c)).count();
        let sum = |it: &mut dyn Iterator<Item = &Cleanable>| it.fold((0, 0), |(n, b), c| (n + 1, b + c.on_disk));
        let plan = sum(&mut self.plan());
        let admin_plan = sum(&mut self.admin_plan());
        self.counts = Counts {
            per_group,
            admin,
            plan,
            admin_plan,
        };
        if self.breakdown_plan {
            let map = self
                .categories
                .get_or_insert_with(|| ve_ui_model::settings::load_categories().unwrap_or_else(|_| CategoryMap::builtin()));
            let plan = ticked_own(&self.look, &self.ticked).chain(ticked_admin(&self.look, &self.admin_ticked));
            self.plan_shares = model::breakdown(plan, map);
        }
    }

    /// Builds the table for the tab shown: the one chosen while it exists, else the first with
    /// anything in it. It holds what the filter shows.
    fn rebuild(&mut self) {
        let tabs = self.tabs();
        let tab = self
            .tab
            .filter(|t| tabs.iter().any(|(x, _)| x == t))
            .or_else(|| tabs.iter().find(|(_, n)| *n > 0).map(|&(t, _)| t))
            .unwrap_or(Tab::Group(Group::Temp));
        let rows = Arc::new(self.rows_of(tab));
        self.shown_tab = Some(tab);
        let hooks = table::Hooks {
            toggle: Some(expand),
            ..table::Hooks::default()
        };
        let mut table = Table::new(TABLE, model::COLUMNS, rows.clone()).with_hooks(hooks);
        // The Cleaner lists each group largest first: the sort an opened row is placed by.
        table.mark_sorted(table::Sort {
            col: model::SIZE_COL,
            descending: true,
        });
        self.table = Some(table);
        self.rows = Some(rows);
    }

    /// The rows of `tab`: what the filter shows, ticked as the Plan is, open as the user left them.
    fn rows_of(&self, tab: Tab) -> CleanRows {
        let (items, admin) = match tab {
            Tab::Group(_) => (&self.look.own, false),
            Tab::Admin => (&self.look.admin, true),
        };
        let at = (0..items.len())
            .filter(|&i| admin || matches!(tab, Tab::Group(g) if items[i].rule.group == g))
            .filter(|&i| self.shown(&items[i]))
            .collect();
        let ticked = if admin { &self.admin_ticked } else { &self.ticked };
        CleanRows::new(
            items.clone(),
            at,
            |c| ticked.contains(&c.key()),
            |c| self.open.contains(&c.key()),
            admin,
            self.look.ages,
            self.now,
        )
    }

    /// What Clean (or the admin step) does, line by line for each Cleanable of its plan: what
    /// the confirmation lists, the same lines each open Plan row shows.
    fn plan_steps(&self, admin: bool) -> Vec<Vec<String>> {
        let (ages, now) = (self.look.ages, self.now);
        if admin {
            self.admin_plan().map(|c| model::steps_of(c, true, ages, now)).collect()
        } else {
            self.plan().map(|c| model::steps_of(c, false, ages, now)).collect()
        }
    }
}

/// Before a confirmation: the steps it lists, the open rows and the Clean that follows all count
/// from now, not from when the Cleanables were last read. A headless scene keeps its own instant.
fn freshen(s: &mut State) {
    if s.engine.is_none() {
        return;
    }
    let st = &mut s.cleaner;
    st.now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(i64::MAX);
    let Some(tab) = st.shown_tab else { return };
    let rows = Arc::new(st.rows_of(tab));
    if let Some(table) = st.table.as_mut() {
        table.set_rows(rows.clone());
    }
    st.rows = Some(rows);
}

/// Opens or closes row `id`'s steps (the table's chevron, Right and Left), keeping the sort,
/// selection and cursor.
fn expand(s: &mut State, id: u32) {
    let st = &mut s.cleaner;
    let (Some(rows), Some(tab)) = (&st.rows, st.shown_tab) else {
        return;
    };
    let key = rows.get(id).key();
    if !st.open.remove(&key) {
        st.open.insert(key);
    }
    let rows = Arc::new(st.rows_of(tab));
    if let Some(table) = st.table.as_mut() {
        table.set_rows(rows.clone());
    }
    st.rows = Some(rows);
}

/// A new [`Look`] from the reader, on the UI thread.
fn take(s: &mut State, look: Look, tx: &mut Tx) {
    let st = &mut s.cleaner;
    // New age limits start the Cleanup Plan over with the new pre-ticking, as rc.1 did.
    let new_ages = look.ages != st.look.ages && st.applied != 0;
    if new_ages {
        st.known.clear();
        st.ticked.clear();
    }
    let fresh = new_ages || look.version != st.applied;
    st.look = Arc::new(look);
    if fresh {
        st.apply(chrono::Utc::now().timestamp_nanos_opt().unwrap_or(i64::MAX));
        st.recount();
        new_table(s, tx);
    }
}

/// At the start of every frame (through `hooks`): hands the Cleaner the age limits Settings
/// holds, once they change. Only a lock on the Cleaner's own state; never the Index.
pub fn poll(s: &mut State) {
    let Some(engine) = &s.engine else { return };
    let settings = &s.settings.settings;
    let ages = Ages {
        temp_days: settings.cleaner_temp_days,
        build_days: settings.cleaner_build_days,
    };
    if s.cleaner.pushed_ages != Some(ages) {
        s.cleaner.pushed_ages = Some(ages);
        engine.shared.cleaner.set_ages(ages);
    }
}

/// Builds the table again (new Cleanables, another tab, a Clean done). The old table's
/// selection goes with it, and so does the row it put in the Inspector.
fn new_table(s: &mut State, tx: &mut Tx) {
    if s.cleaner.table.as_ref().is_some_and(|t| t.selection().count() > 0) {
        s.selection = None;
    }
    s.cleaner.rebuild();
    tx.invalidate_memos_by_prefix(format!("{TABLE}/"));
}

fn view(s: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    let st = &s.cleaner;
    let look = &*st.look;
    let mut page = col()
        .key("page/cleaner")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(theme::GAP)
        .child(widgets::page_title(PAGE.title, p))
        .child(
            text(format!(
                "Temporary files, caches and build artefacts, found in the Index and confirmed by Cleanup Rules (add your own in cleanup.toml). Pre-ticked: temporary files untouched for {} days and build artefacts whose project is untouched for {} days (the limits are in Settings), never anything used in the last {} days. Last used is when a file in its project last changed. Open a row to see exactly what Clean does with it.",
                look.ages.temp_days, look.ages.build_days, ve_engine::cleaner::rules::RECENT_DAYS
            ))
            .key("cleaner/about")
            .w_full()
            .wrap()
            .font(theme::SMALL)
            .color(p.muted),
        );
    if !look.rules.errors.is_empty() {
        let mut problems = col()
            .key("cleaner/rule-errors")
            .w_full()
            .gap(theme::TIGHT)
            .child(warning("Some Cleanup Rules were not read; the others still work:", p));
        for e in &look.rules.errors {
            problems = problems.child(warning(e, p));
        }
        page = page.child(problems);
    }
    page = page.child(plan_bar(s, p));
    if let Some(report) = report(st, p) {
        page = page.child(report);
    }
    page = page.child(list(s, p));
    // The dialog goes at the page's root, over the whole window.
    if let Some(confirm) = st.confirm {
        page = page.child(dialog(st, confirm, cx.window_size(), p));
    }
    page
}

fn card(key: &str, p: &Palette) -> El {
    col()
        .key(key)
        .w_full()
        .padding(theme::CARD_PAD)
        .gap(theme::GAP)
        .radius(theme::RADIUS_CARD)
        .fill(p.surface)
        .border(1.0, p.border)
}

fn warning(words: &str, p: &Palette) -> El {
    text(words).w_full().wrap().font(theme::BODY).color(p.warning)
}

/// "1,234 of 5,678 Entries checked", or the count alone while the total is unknown.
fn progress(done: u64, total: Option<u64>, what: &str) -> String {
    match total {
        Some(n) if n > 0 => format!("{} of {} {what}", count(done), count(n)),
        _ => format!("{} {what}", count(done)),
    }
}

/// The Cleanup Plan and its buttons, above the list so they are never a scroll away.
fn plan_bar(s: &State, p: &Palette) -> El {
    let st = &s.cleaner;
    let ((n, bytes), (admin_n, admin_bytes)) = (st.counts.plan, st.counts.admin_plan);
    let mut summary = format!("Cleanup Plan: {} selected, {}", count(n as u64), size(bytes));
    if !st.look.admin.is_empty() {
        summary.push_str(&format!(" · Admin only: {} selected, {}", count(admin_n as u64), size(admin_bytes)));
    }
    let busy = st.look.clean.is_some();
    let admin_why = if !CAN_ELEVATE {
        Some("This system cannot run the command elevated from here; run it yourself.")
    } else if st.look.admin.is_empty() {
        Some("Nothing here needs admin rights.")
    } else if admin_n == 0 {
        Some("Tick something under Admin only first.")
    } else {
        None
    };
    let buttons = row()
        .key("cleaner/plan")
        .w_full()
        .gap(theme::INNER)
        .center_y()
        .child(
            text(summary)
                .key("cleaner/plan/summary")
                .font(theme::BODY_STRONG)
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(widgets::button(
            "cleaner/clean",
            "Clean",
            // The open dialog's button is the one primary while it asks.
            if st.confirm.is_some() { Button::Secondary } else { Button::Primary },
            busy || n == 0,
            p,
            |s: &mut State, _: &mut Tx| {
                freshen(s);
                s.cleaner.confirm = Some(Confirm::Clean);
            },
        ))
        .child(widgets::button(
            "cleaner/admin-clean",
            "Clean as admin…",
            Button::Secondary,
            busy || admin_why.is_some(),
            p,
            |s: &mut State, _: &mut Tx| {
                freshen(s);
                s.cleaner.confirm = Some(Confirm::Admin);
            },
        ));
    let mut bar = card("cleaner/plan-card", p).child(buttons);
    let line = if let Some((done, total)) = st.look.clean {
        let what = if st.cleaning_admin { "Cleanables (as admin)" } else { "Cleanables" };
        Some((format!("Cleaning: {}", progress(done, total, what)), p.muted))
    } else if let Some((words, ok)) = &st.outcome {
        Some((words.clone(), if *ok { p.muted } else { p.warning }))
    } else if busy {
        None
    } else if n == 0 {
        Some(("Tick what to clean first: select rows, then Add to Plan.".to_owned(), p.muted))
    } else {
        None
    };
    if let Some((words, ink)) = line {
        bar = bar.child(text(words).key("cleaner/plan/line").w_full().wrap().font(theme::SMALL).color(ink));
    }
    bar.child(breakdown(st, p))
}

/// What the commands of the last Clean said: each argv, where it ran, its exit and output.
fn report(st: &CleanerState, p: &Palette) -> Option<El> {
    if st.report.is_empty() {
        return None;
    }
    let mut entries = col().key("cleaner/report/list").w_full().gap(theme::GAP);
    for (i, r) in st.report.iter().enumerate() {
        let (status, ink, output) = match &r.result {
            Ok((Some(0), out)) => ("exit status 0".to_owned(), p.muted, out.as_str()),
            Ok((Some(code), out)) => (format!("failed: exit status {code}"), p.warning, out.as_str()),
            Ok((None, out)) => ("failed: stopped by a signal".to_owned(), p.warning, out.as_str()),
            Err(why) => (format!("not run: {why}"), p.warning, ""),
        };
        let mut entry = col()
            .key(format!("cleaner/report/{i}"))
            .w_full()
            .gap(theme::TIGHT)
            .child(
                text(format!("{}  (in {})", r.argv, r.cwd.display()))
                    .w_full()
                    .wrap()
                    .font(theme::BODY)
                    .color(p.text),
            )
            .child(text(status).font(theme::SMALL).color(ink));
        if !output.is_empty() {
            entry = entry.child(text(output.trim_end()).w_full().wrap().font(theme::SMALL).color(p.muted));
        }
        entries = entries.child(entry);
    }
    Some(
        card("cleaner/report", p)
            .child(text("Output of the last Clean").font(theme::BODY_STRONG).color(p.text))
            .child(
                col()
                    .key("cleaner/report/scroll")
                    .w_full()
                    .max_h(REPORT_MAX_H)
                    .scroll(rune::ScrollSpec::default())
                    .child(entries),
            ),
    )
}

/// The search line, the tabs, what Admin only means, and the table.
fn list(s: &State, p: &Palette) -> El {
    let st = &s.cleaner;
    let look = &*st.look;
    let status = if look.looking {
        match look.search {
            Some((done, total)) if total.is_some_and(|n| n > 0) => {
                let what = if look.sizing { "Cleanables measured" } else { "Entries checked" };
                format!("Looking for Cleanables… {}", progress(done, total, what))
            }
            _ => "Looking for Cleanables…".to_owned(),
        }
    } else if look.paused {
        "The search was cancelled.".to_owned()
    } else {
        format!("{} found", counted((look.own.len() + look.admin.len()) as u64, "Cleanable"))
    };
    let field = controls::field(
        "cleaner/filter",
        "Filter",
        &st.filter,
        "Filter: since:30d, at:/path or text",
        false,
        p,
        |s: &mut State| &mut s.cleaner.filter,
    )
    .on_input_change(filter_typed);
    let shown = st.rows.as_ref().map_or(0, |r| r.item_ids().count());
    // The filter and its Select all / Select none share the search line, so the table keeps the
    // height. Show in Browse is the Inspector's, for the Cleanable in it.
    let mut search = row()
        .key("cleaner/search")
        .w_full()
        .gap(theme::INNER)
        .center_y()
        .child(
            text(status)
                .key("cleaner/search/status")
                .font(theme::BODY)
                .color(p.muted)
                .max_w(STATUS_MAX_W)
                .min_w(0.0)
                .truncate(),
        )
        .child(row().grow(1.0).min_w(0.0).child(controls::field_box(field, p)))
        .child(widgets::button(
            "cleaner/select-all",
            "Select all",
            Button::Secondary,
            shown == 0,
            p,
            |s: &mut State, tx: &mut Tx| tick_shown(s, true, tx),
        ))
        .child(widgets::button(
            "cleaner/select-none",
            "Select none",
            Button::Secondary,
            shown == 0,
            p,
            |s: &mut State, tx: &mut Tx| tick_shown(s, false, tx),
        ));
    if look.looking {
        search = search.child(widgets::button(
            "cleaner/cancel-search",
            "Cancel",
            Button::Ghost,
            s.engine.is_none(),
            p,
            |s: &mut State, _: &mut Tx| {
                if let Some(engine) = &s.engine {
                    cleaner::cancel_look(&engine.shared);
                }
            },
        ));
    }
    search = search.child(widgets::button(
        "cleaner/look-again",
        "Look again",
        Button::Secondary,
        look.looking || s.engine.is_none(),
        p,
        |s: &mut State, _: &mut Tx| {
            if let Some(engine) = &s.engine {
                engine.shared.cleaner.look_again();
            }
        },
    ));

    let tabs = st.tabs();
    let labels: Vec<String> = tabs.iter().map(|&(t, n)| format!("{} ({})", t.title(), count(n as u64))).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let ids: Vec<Tab> = tabs.iter().map(|&(t, _)| t).collect();
    let chosen = st.shown_tab.and_then(|t| ids.iter().position(|&x| x == t)).unwrap_or(0);
    let picker = controls::segmented("cleaner/tabs", &labels, chosen, p, move |s: &mut State, i, tx: &mut Tx| {
        s.cleaner.tab = Some(ids[i]);
        new_table(s, tx);
    });

    let selected = st.table.as_ref().map_or(0, |t| t.selection().count());
    let tick_row = row()
        .key("cleaner/ticks")
        .w_full()
        .gap(theme::INNER)
        .center_y()
        .child(picker)
        .child(el().grow(1.0))
        .child(widgets::button(
            "cleaner/tick",
            "Add to Plan",
            Button::Secondary,
            selected == 0,
            p,
            |s: &mut State, tx: &mut Tx| tick(s, true, tx),
        ))
        .child(widgets::button(
            "cleaner/untick",
            "Remove from Plan",
            Button::Secondary,
            selected == 0,
            p,
            |s: &mut State, tx: &mut Tx| tick(s, false, tx),
        ));

    let mut list = col()
        .key("cleaner/list-card")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(theme::GAP)
        .child(search);
    if let Some(why) = &st.filter_error {
        list = list.child(
            text(why.as_str())
                .key("cleaner/filter/error")
                .w_full()
                .wrap()
                .font(theme::SMALL)
                .color(p.negative),
        );
    }
    list = list.child(tick_row);
    if st.shown_tab == Some(Tab::Admin) {
        list = list.child(
            text("You do not own these (or something inside them), so the normal Clean never touches them. Each is removed only by Clean as admin, which shows the exact command first.")
                .key("cleaner/admin-intro")
                .w_full()
                .wrap()
                .font(theme::SMALL)
                .color(p.muted),
        );
        if !st.admin_report.is_empty() {
            list = list.child(warning("Not removed by the last admin step:", p));
            for (path, why) in &st.admin_report {
                list = list.child(warning(&format!("{} ({why})", path.display()), p));
            }
        }
    }
    let empty = st.table.as_ref().is_none_or(|t| t.len() == 0);
    if empty {
        let words = if look.looking {
            "Looking for Cleanables…"
        } else if st.query.is_some() {
            "Nothing here matches the filter."
        } else {
            "Nothing to clean here."
        };
        list.child(text(words).key("cleaner/empty").font(theme::BODY).color(p.muted))
    } else {
        list.child(table::view(s, |s| s.cleaner.table.as_ref(), |s| s.cleaner.table.as_mut(), p))
    }
}

/// Ticks (`on`) or unticks the rows selected in the table.
fn tick(s: &mut State, on: bool, tx: &mut Tx) {
    let Some(table) = &s.cleaner.table else { return };
    let ids: Vec<u32> = table.selected_ids().collect();
    tick_ids(s, &ids, on, tx);
}

/// Select all (`on`) and Select none: ticks or unticks every Cleanable the table shows, which
/// is the tab's rows the filter lets through, and nothing it hides.
fn tick_shown(s: &mut State, on: bool, tx: &mut Tx) {
    let Some(rows) = &s.cleaner.rows else { return };
    let ids: Vec<u32> = rows.item_ids().collect();
    tick_ids(s, &ids, on, tx);
}

/// Ticks (`on`) or unticks rows `ids` (a step's row stands for its Cleanable).
fn tick_ids(s: &mut State, ids: &[u32], on: bool, tx: &mut Tx) {
    let st = &mut s.cleaner;
    let Some(rows) = &st.rows else { return };
    let set = if rows.admin { &mut st.admin_ticked } else { &mut st.ticked };
    for &id in ids {
        let c = rows.get(id);
        if rows.admin && c.rule.is_command() {
            continue;
        }
        rows.set_ticked(id, on);
        if on {
            set.insert(c.key());
        } else {
            set.remove(&c.key());
        }
    }
    st.outcome = None;
    st.recount();
    tx.invalidate_memos_by_prefix(format!("{TABLE}/"));
}

/// The filter was edited: a text that parses as a Query narrows the list to what it matches
/// (empty: everything); one that does not says why, as the Query box does, and the list keeps
/// the last filter that parsed.
fn filter_typed(s: &mut State, tx: &mut Tx) {
    let text = s.cleaner.filter.text.trim().to_owned();
    let st = &mut s.cleaner;
    // `since:` and Last used count from the same instant; a headless scene keeps its own.
    if s.engine.is_some() {
        st.now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(i64::MAX);
    }
    if text.is_empty() {
        st.query = None;
        st.filter_error = None;
    } else {
        let categories = st
            .categories
            .get_or_insert_with(|| ve_ui_model::settings::load_categories().unwrap_or_else(|_| CategoryMap::builtin()));
        let now = chrono::DateTime::from_timestamp_nanos(st.now).with_timezone(&chrono::Local);
        match Query::parse(&text, &QueryContext::new(categories.clone(), now)) {
            Ok(q) => {
                st.query = Some(q);
                st.filter_error = None;
            }
            Err(e) => {
                st.filter_error = Some(e.to_string());
                return;
            }
        }
    }
    st.recount();
    new_table(s, tx);
}

/// The Category breakdown of All Cleanables or of the Cleanup Plan: one bar split by Category,
/// and the largest Categories under it.
fn breakdown(st: &CleanerState, p: &Palette) -> El {
    let (shares, whole) = if st.breakdown_plan {
        (&st.plan_shares.0, st.plan_shares.1)
    } else {
        (&st.look.breakdown.0, st.look.breakdown.1)
    };
    let scope = controls::segmented(
        "cleaner/breakdown-scope",
        &["All Cleanables", "Cleanup Plan"],
        usize::from(st.breakdown_plan),
        p,
        |s: &mut State, i, _: &mut Tx| {
            s.cleaner.breakdown_plan = i == 1;
            s.cleaner.recount();
        },
    );
    let head = row()
        .key("cleaner/breakdown/head")
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(text("By Category").font(theme::BODY_STRONG).color(p.text))
        .child(scope)
        .child(el().grow(1.0))
        .child(text(size(whole)).font(theme::BODY).color(p.muted));
    let c = col().key("cleaner/breakdown").w_full().gap(theme::INNER).child(head);
    if shares.is_empty() || whole == 0 {
        let words = if st.breakdown_plan { "Nothing ticked." } else { "No Cleanables." };
        return c.child(caption(words, p));
    }
    let mut bar = row()
        .key("cleaner/breakdown/bar")
        .w_full()
        .h(BAR_H)
        .radius(BAR_H / 2.0)
        .fill(p.free)
        .clip_rounded(BAR_H / 2.0);
    let mut legend = row().key("cleaner/breakdown/legend").w_full().gap(theme::PAD);
    for (i, share) in shares.iter().enumerate() {
        let part = share.on_disk as f32 / whole as f32;
        let hue = p.category(share.category);
        bar = bar.child(el().grow(part).min_w(0.0).h_full().fill(hue));
        if i < SHARES {
            legend = legend.child(
                row()
                    .key(format!("cleaner/breakdown/{i}"))
                    .gap(theme::INNER)
                    .center_y()
                    .child(el().size(SWATCH, SWATCH).radius(theme::RADIUS_CHIP / 2.0).fill(hue))
                    .child(text(share.category.name()).font(theme::SMALL).color(p.text))
                    .child(text(size(share.on_disk)).font(theme::SMALL).color(p.muted)),
            );
        }
    }
    c.child(bar).child(legend)
}

/// The confirmation before a Clean or the admin step: what it removes and runs, and that it
/// cannot be undone.
fn dialog(st: &CleanerState, confirm: Confirm, window: (f32, f32), p: &Palette) -> El {
    let (title, ok, body) = match confirm {
        Confirm::Clean => (
            confirm.title(),
            "Clean",
            col()
                .w_full()
                .gap(theme::INNER)
                .child(body_text(clean_words(st), p))
                .child(steps_list(st, false, p)),
        ),
        Confirm::Admin => {
            let (n, bytes) = st.counts.admin_plan;
            let paths: Vec<PathBuf> = st.admin_plan().map(|c| c.path.clone()).collect();
            let words = format!(
                "This permanently removes {}, freeing about {}, and cannot be undone. Anything that no longer matches is skipped and reported. It runs:",
                counted(n as u64, "Cleanable"),
                size(bytes)
            );
            let command = text(admin_command(&paths))
                .key("cleaner/confirm/command")
                .w_full()
                .wrap()
                .font(theme::SMALL)
                .color(p.text);
            (
                confirm.title(),
                "Clean as admin",
                col()
                    .w_full()
                    .gap(theme::INNER)
                    .child(body_text(words, p))
                    .child(
                        col()
                            .w_full()
                            .max_h(COMMAND_MAX_H)
                            .padding(theme::INNER)
                            .radius(theme::RADIUS_CONTROL)
                            .fill(p.raised)
                            .scroll(rune::ScrollSpec::default())
                            .child(command),
                    )
                    .child(steps_list(st, true, p)),
            )
        }
    };
    let footer = row()
        .w_full()
        .gap(theme::INNER)
        .child(el().grow(1.0))
        .child(widgets::button(
            "cleaner/confirm/cancel",
            "Cancel",
            Button::Secondary,
            false,
            p,
            |s: &mut State, _: &mut Tx| s.cleaner.confirm = None,
        ))
        .child(widgets::button(
            "cleaner/confirm/ok",
            ok,
            Button::Primary,
            false,
            p,
            move |s: &mut State, _: &mut Tx| {
                s.cleaner.confirm = None;
                clean(s, confirm == Confirm::Admin);
            },
        ));
    controls::dialog("cleaner/confirm", title, body, footer, window, p, |s: &mut State| {
        s.cleaner.confirm = None
    })
}

/// What Clean's confirmation says it does.
fn clean_words(st: &CleanerState) -> String {
    let (n, bytes) = st.counts.plan;
    let commands = st.plan().filter(|c| c.rule.is_command()).count();
    let mut what = format!(
        "This permanently removes {}",
        counted(n.saturating_sub(commands) as u64, "Cleanable")
    );
    if commands > 0 {
        what.push_str(&format!(" and runs {}", counted(commands as u64, "command")));
    }
    format!("{what}, freeing about {}. It bypasses the Trash and cannot be undone.", size(bytes))
}

fn body_text(words: String, p: &Palette) -> El {
    text(words).w_full().wrap().font(theme::BODY).color(p.text)
}

/// The steps of the whole Clean (or admin step), one block per Cleanable, as each open Plan row
/// shows its own.
fn steps_list(st: &CleanerState, admin: bool, p: &Palette) -> El {
    let mut list = col().key("cleaner/confirm/steps/list").w_full().gap(theme::INNER);
    let mut i = 0;
    for steps in st.plan_steps(admin) {
        let mut block = col().w_full().gap(theme::TIGHT);
        for (j, step) in steps.into_iter().enumerate() {
            block = block.child(
                text(step)
                    .key(format!("cleaner/confirm/step/{i}"))
                    .w_full()
                    .wrap()
                    .font(theme::SMALL)
                    .color(if j == 0 { p.text } else { p.muted }),
            );
            i += 1;
        }
        list = list.child(block);
    }
    col()
        .key("cleaner/confirm/steps")
        .w_full()
        .max_h(STEPS_MAX_H)
        .padding(theme::INNER)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.raised)
        .scroll(rune::ScrollSpec::default())
        .child(list)
}

/// Starts a Clean of the Cleanup Plan (or the admin step of its admin part) as a Task, run off
/// the UI thread; [`finished`] takes its outcome.
fn clean(s: &mut State, admin: bool) {
    let (Some(engine), Some(handle)) = (s.engine.clone(), s.cleaner.handle.clone()) else {
        return;
    };
    let st = &mut s.cleaner;
    let plan: Vec<Planned> = if admin {
        st.admin_plan().map(|c| (c.rule.clone(), c.path.clone(), None)).collect()
    } else {
        // Ticked for being old: the age is tested again on disk just before removal. The same
        // instant as the steps the Plan rows and the confirmation showed.
        cleaner::plan(st.plan(), st.look.ages, st.now)
    };
    if plan.is_empty() {
        return;
    }
    let started = if admin {
        cleaner::start_admin_clean(&engine.shared, plan)
    } else {
        cleaner::start_clean(&engine.shared, plan)
    };
    // A Clean cannot run twice, whichever client started it.
    let Some(run) = started else {
        st.outcome = Some(("A Clean is already running.".to_owned(), false));
        return;
    };
    st.cleaning_admin = admin;
    st.outcome = None;
    let spawned = rune::task::spawn("ve-clean", move || {
        let outcome = run.run();
        // Wakes the readers of the changed Index.
        (engine.shared.repaint)();
        handle.update(move |s, tx| finished(s, outcome, admin, tx));
    });
    if let Err(e) = spawned {
        s.cleaner.outcome = Some((format!("Could not start the Clean: {e}"), false));
    }
}

/// The On-disk Size of the Plan's Cleanables a Clean removed, to set against the Cleanup Plan's
/// total (#153). A command rule's space is not counted: its command reports what it did.
fn freed(st: &CleanerState, outcome: &Outcome, admin: bool) -> u64 {
    let removed: HashSet<&std::path::Path> = outcome.removed.iter().map(PathBuf::as_path).collect();
    let counts = |c: &&Cleanable| removed.contains(c.path.as_path());
    if admin {
        st.admin_plan().filter(counts).map(|c| c.on_disk).sum()
    } else {
        st.plan().filter(counts).map(|c| c.on_disk).sum()
    }
}

/// What a Clean did: its line, the commands' output, and the Plan emptied of what it covered.
fn finished(s: &mut State, outcome: Outcome, admin: bool, tx: &mut Tx) {
    let st = &mut s.cleaner;
    let freed = size(freed(st, &outcome, admin));
    let removed = counted(outcome.removed.len() as u64, "Cleanable");
    if admin {
        let ok = outcome.skipped.is_empty();
        st.outcome = Some((
            format!(
                "Permanently removed {removed} with admin rights, freeing {freed}; {} not removed (listed under Admin only).",
                count(outcome.skipped.len() as u64)
            ),
            ok,
        ));
        st.admin_ticked.clear();
        st.admin_report = outcome.skipped;
    } else {
        let failed = outcome.commands.iter().filter(|c| !c.succeeded()).count();
        let mut words = format!("Permanently removed {removed}, freeing {freed}.");
        if !outcome.commands.is_empty() {
            words.push_str(&format!(
                " Ran {}, {} failed.",
                counted(outcome.commands.len() as u64, "command"),
                count(failed as u64)
            ));
        }
        if !outcome.skipped.is_empty() {
            let why: Vec<String> = outcome.skipped.iter().map(|(p, w)| format!("{} ({w})", p.display())).collect();
            words.push_str(&format!(" Skipped {}: {}", count(outcome.skipped.len() as u64), why.join("; ")));
        }
        st.outcome = Some((words, outcome.skipped.is_empty() && failed == 0));
        st.ticked.clear();
        st.report = outcome.commands;
    }
    st.recount();
    new_table(s, tx);
}

/// The `cleaner` scene: Cleanables of every group, a command rule among them, one admin-only,
/// a Plan of two, and the output of a Clean that ran a command.
pub fn scene(s: &mut State) {
    use ve_core::{EntryId, Totals};
    // Linux's built-in rules on every platform: the scene's paths and rules are Linux ones, and
    // some of them (User cache folder, User temp folder) are not built in on Windows.
    let rules = ve_engine::cleaner::rules::builtin("linux").rules;
    let rule = |name: &str| rules.iter().find(|r| r.name == name).expect("a built-in rule").clone();
    let t = |on_disk: u64, files: u64| Totals {
        logical: on_disk,
        on_disk,
        files,
    };
    let now = s.reading.now * 1_000_000_000;
    let day = 86_400 * 1_000_000_000i64;
    let item = |name: &str, path: &str, on_disk: u64, exts: Vec<(&str, Totals)>, days_old: i64| Cleanable {
        rule: rule(name),
        path: path.into(),
        entry: EntryId(0),
        on_disk,
        exts: exts.into_iter().map(|(e, t)| (e.to_owned(), t)).collect(),
        newest: now - days_old * day,
    };
    const MB: u64 = 1 << 20;
    let own = vec![
        item(
            "Rust build artefacts",
            "/home/me/src/engine/target",
            4_200 * MB,
            vec![("rlib", t(3_000 * MB, 900)), ("o", t(1_200 * MB, 4_000))],
            60,
        ),
        item(
            "node_modules",
            "/home/me/src/site/node_modules",
            640 * MB,
            vec![("js", t(500 * MB, 30_000)), ("json", t(140 * MB, 4_000))],
            3,
        ),
        item(
            "User cache folder",
            "/home/me/.cache/mozilla",
            1_100 * MB,
            vec![("", t(1_000 * MB, 9_000)), ("png", t(100 * MB, 800))],
            0,
        ),
        item(
            "User cache folder",
            "/home/me/.cache/pip",
            380 * MB,
            vec![("whl", t(380 * MB, 120))],
            20,
        ),
        item("npm cache", "/home/me/.npm", 310 * MB, vec![("tgz", t(310 * MB, 2_000))], 90),
        item(
            "User temp folder",
            "/tmp/build-4711",
            96 * MB,
            vec![("log", t(6 * MB, 3)), ("tar", t(90 * MB, 1))],
            40,
        ),
    ];
    let admin = vec![item(
        "Rust build artefacts",
        "/home/me/src/legacy/target",
        220 * MB,
        vec![("o", t(220 * MB, 400))],
        120,
    )];
    let categories = CategoryMap::builtin();
    let breakdown = model::breakdown(own.iter().chain(admin.iter()), &categories);
    let look = Look {
        own: Arc::new(own),
        admin: Arc::new(admin),
        version: 1,
        ages: ve_engine::cleaner::Ages {
            temp_days: 7,
            build_days: 30,
        },
        breakdown: Arc::new(breakdown),
        ..Look::default()
    };
    s.cleaner = CleanerState {
        categories: Some(categories),
        tab: Some(Tab::Group(Group::Build)),
        report: vec![CommandReport {
            argv: "npm cache clean --force".into(),
            cwd: "/home/me/.npm".into(),
            result: Ok((Some(0), "npm WARN using --force Recommended protections disabled.".into())),
        }],
        outcome: Some((
            "Permanently removed 2 Cleanables, freeing 4.20 GB. Ran 1 command, 0 failed.".into(),
            true,
        )),
        ..CleanerState::default()
    };
    s.cleaner.look = Arc::new(look);
    s.cleaner.apply(now);
    s.cleaner.recount();
    // The build artefacts open to the steps of Clean.
    s.cleaner.open.insert(s.cleaner.look.own[0].key());
    s.cleaner.rebuild();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use ve_core::{Category, Totals};

    fn scene() -> State {
        let mut s = State::default();
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "cleaner").unwrap().1)(&mut s);
        s
    }

    fn runtime(s: State) -> Runtime<State> {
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
        // Rows past a frame's text budget are drawn in full on the next frames.
        rt.update(|s, tx| {
            table::poll(s, tx);
        });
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
    fn the_clean_result_names_the_space_it_freed() {
        let s = scene();
        let plan: Vec<(PathBuf, u64)> = s.cleaner.plan().map(|c| (c.path.clone(), c.on_disk)).collect();
        assert!(plan.len() >= 2, "the scene's Plan holds two Cleanables or more");
        // One removed, one skipped: only the removed one's space counts.
        let outcome = Outcome {
            removed: vec![plan[0].0.clone()],
            skipped: vec![(plan[1].0.clone(), "in use".into())],
            commands: Vec::new(),
        };
        assert_eq!(freed(&s.cleaner, &outcome, false), plan[0].1);
        let mut rt = runtime(s);
        rt.update(|s, tx| finished(s, outcome, false, tx));
        let words = &rt.state.cleaner.outcome.as_ref().unwrap().0;
        let want = format!("Permanently removed 1 Cleanable, freeing {}.", size(plan[0].1));
        assert!(words.starts_with(&want), "{words}");
    }

    fn planned(s: &State) -> Vec<String> {
        let mut v: Vec<String> = s.cleaner.plan().map(|c| c.path.display().to_string()).collect();
        v.sort();
        v
    }

    #[test]
    fn breakdown_sums_extensions_into_categories_largest_first() {
        let t = |on_disk, files| Totals {
            logical: on_disk,
            on_disk,
            files,
        };
        let rule = ve_engine::cleaner::rules::load(None).rules[0].clone();
        let cleanable = |exts| Cleanable {
            rule: rule.clone(),
            path: "/x".into(),
            entry: ve_core::EntryId(0),
            on_disk: 0,
            exts,
            newest: 0,
        };
        let a = cleanable(vec![("rs".into(), t(10, 2)), ("mp4".into(), t(50, 1))]);
        let b = cleanable(vec![("rs".into(), t(5, 1)), (String::new(), t(1, 1))]);
        let (rows, whole) = model::breakdown([&a, &b].into_iter(), &CategoryMap::default());
        assert_eq!(whole, 66);
        assert_eq!(rows[0].category, Category::Video);
        let code = rows.iter().find(|r| r.category == Category::Code).unwrap();
        assert_eq!((code.on_disk, code.files), (15, 3));
    }

    #[test]
    fn only_old_temporary_files_and_build_artefacts_are_pre_ticked() {
        // The build artefacts 60 days old and the temporary files 40 days old; not the ones 3
        // days old, nor the caches (the npm cache 90 days old), nor anything admin-only.
        assert_eq!(planned(&scene()), ["/home/me/src/engine/target", "/tmp/build-4711"]);
        assert!(scene().cleaner.admin_ticked.is_empty());
    }

    #[test]
    fn a_new_look_keeps_the_users_choices_and_pre_ticks_only_what_is_new() {
        let mut s = scene();
        s.cleaner.ticked.remove(&s.cleaner.look.own[0].key());
        let mut look = (*s.cleaner.look).clone();
        look.version = 2;
        let mut rt = runtime(s);
        rt.update(move |s, tx| take(s, look, tx));
        let got = planned(&rt.state);
        assert_eq!(got, ["/tmp/build-4711"]);
    }

    #[test]
    fn new_age_limits_start_the_plan_over() {
        let mut s = scene();
        s.cleaner.ticked.remove(&s.cleaner.look.own[0].key());
        let mut look = (*s.cleaner.look).clone();
        look.ages.build_days = 45;
        let mut rt = runtime(s);
        rt.update(move |s, tx| take(s, look, tx));
        assert_eq!(planned(&rt.state), ["/home/me/src/engine/target", "/tmp/build-4711"]);
    }

    #[test]
    fn selected_rows_go_in_and_out_of_the_plan_and_the_counts_follow() {
        let mut s = scene();
        s.cleaner.open.clear();
        s.cleaner.rebuild();
        let mut rt = runtime(s);
        // The Build Artefacts tab: engine/target, then site/node_modules.
        assert_eq!(rt.state.cleaner.table.as_ref().unwrap().len(), 2);
        click(&mut rt, &format!("{TABLE}/r1"));
        click(&mut rt, "cleaner/tick");
        assert!(planned(&rt.state).contains(&"/home/me/src/site/node_modules".to_owned()));
        assert_eq!(rt.state.cleaner.counts.plan.0, 3);
        click(&mut rt, "cleaner/untick");
        assert_eq!(rt.state.cleaner.counts.plan.0, 2);
    }

    #[test]
    fn clean_asks_first_with_a_real_plural() {
        let mut s = scene();
        // Clean needs an Engine; the dialog does not.
        let npm = s.cleaner.look.own.iter().find(|c| c.rule.is_command()).unwrap().key();
        s.cleaner.ticked.insert(npm);
        s.cleaner.recount();
        s.cleaner.confirm = Some(Confirm::Clean);
        let rt = runtime(s);
        assert!(rt.find("cleaner/confirm").is_some(), "dialog drawn");
        // engine/target and build-4711 removed, npm cache clean run.
        assert!(
            clean_words(&rt.state.cleaner).starts_with("This permanently removes 2 Cleanables and runs 1 command, freeing about "),
            "{}",
            clean_words(&rt.state.cleaner)
        );
    }

    #[test]
    fn the_admin_tab_lists_what_the_user_does_not_own() {
        let mut rt = runtime(scene());
        click(&mut rt, &format!("{TABLE}/r0"));
        assert!(rt.state.selection.is_some(), "the row is in the Inspector");
        let admin = format!("cleaner/tabs/{} (1)", Tab::Admin.title());
        click(&mut rt, &admin);
        assert_eq!(rt.state.cleaner.shown_tab, Some(Tab::Admin));
        assert_eq!(rt.state.cleaner.table.as_ref().unwrap().len(), 1);
        assert!(rt.find("cleaner/admin-intro").is_some());
        assert!(rt.state.selection.is_none(), "the old tab's row left the Inspector");
    }

    fn filter(rt: &mut Runtime<State>, text: &str) {
        let text = text.to_owned();
        rt.update(move |s, tx| {
            s.cleaner.filter = TextEdit::new(&text);
            filter_typed(s, tx);
        });
        rt.frame(0.0);
    }

    fn shown(s: &State) -> Vec<String> {
        let rows = s.cleaner.rows.as_ref().unwrap();
        rows.item_ids().map(|id| rows.get(id).path.display().to_string()).collect()
    }

    #[test]
    fn select_all_with_a_filter_ticks_only_the_rows_it_shows() {
        let mut rt = runtime(scene());
        // Build Artefacts: engine/target (last used 60 days ago, ticked), site/node_modules (3).
        filter(&mut rt, "since:30d");
        assert_eq!(shown(&rt.state), ["/home/me/src/site/node_modules"]);
        assert!(
            rt.find("cleaner/tabs/Build Artefacts (1)").is_some(),
            "the tabs count what the filter shows"
        );
        click(&mut rt, "cleaner/select-all");
        // engine/target stays as it was, hidden; mozilla matches but is on the Caches tab.
        assert_eq!(
            planned(&rt.state),
            ["/home/me/src/engine/target", "/home/me/src/site/node_modules", "/tmp/build-4711"]
        );
        click(&mut rt, "cleaner/select-none");
        assert_eq!(planned(&rt.state), ["/home/me/src/engine/target", "/tmp/build-4711"]);
        // No filter: Select none acts on the whole tab.
        filter(&mut rt, "");
        click(&mut rt, "cleaner/select-none");
        assert_eq!(planned(&rt.state), ["/tmp/build-4711"]);
    }

    #[test]
    fn an_invalid_filter_says_why_as_the_query_box_does_and_keeps_the_last_one() {
        let mut rt = runtime(scene());
        filter(&mut rt, "engine");
        assert_eq!(shown(&rt.state), ["/home/me/src/engine/target"]);
        filter(&mut rt, "since:soon");
        let context = QueryContext::new(CategoryMap::builtin(), chrono::Local::now());
        let why = Query::parse("since:soon", &context).unwrap_err().to_string();
        assert_eq!(rt.state.cleaner.filter_error.as_deref(), Some(why.as_str()));
        assert!(rt.find("cleaner/filter/error").is_some());
        assert_eq!(shown(&rt.state), ["/home/me/src/engine/target"]);
        filter(&mut rt, "node_modules");
        assert!(rt.state.cleaner.filter_error.is_none() && rt.find("cleaner/filter/error").is_none());
    }

    #[test]
    fn each_cleanable_says_when_it_was_last_used_and_marks_the_recent_ones() {
        let rt = runtime(scene());
        let rows = rt.state.cleaner.rows.clone().unwrap();
        let used: Vec<String> = rows.item_ids().map(|id| table::Rows::cell(&*rows, id, 2).into_owned()).collect();
        assert_eq!(used, ["2 months ago", "3 days ago · recently used"]);
    }

    #[test]
    fn open_rows_show_what_clean_runs_and_the_confirmation_lists_the_same() {
        let mut rt = runtime(scene());
        let st = &rt.state.cleaner;
        let rows = st.rows.clone().unwrap();
        let steps: Vec<String> = (0..table::Rows::len(&*rows) as u32)
            .filter_map(|id| rows.step(id).map(str::to_owned))
            .collect();
        // What Clean hands the Cleaner for engine/target, in the words of its steps.
        let target = st.plan().find(|c| c.path.ends_with("engine/target")).unwrap();
        let runs = cleaner::plan([target], st.look.ages, st.now);
        assert_eq!(runs[0].2, Some(30), "ticked for its age, so rechecked on disk");
        assert_eq!(steps, ve_engine::cleaner::rules::steps(&runs[0], false));
        assert_eq!(steps[0], "Removes /home/me/src/engine/target permanently");
        // The confirmation lists the steps of the whole Plan: these, then build-4711's.
        let all: Vec<String> = st.plan_steps(false).concat();
        let whole = cleaner::plan(st.plan(), st.look.ages, st.now);
        let expected: Vec<String> = whole.iter().flat_map(|p| ve_engine::cleaner::rules::steps(p, false)).collect();
        assert_eq!(all, expected);
        assert_eq!(all[..2], steps[..]);
        rt.update(|s, _| s.cleaner.confirm = Some(Confirm::Clean));
        rt.frame(0.0);
        for i in 0..all.len() {
            assert!(rt.find(&format!("cleaner/confirm/step/{i}")).is_some(), "step {i} drawn");
        }
        rt.update(|s, _| s.cleaner.confirm = None);
        rt.frame(0.0);
        // The Inspector says them whole, for the row in it.
        click(&mut rt, &format!("{TABLE}/r0"));
        let said = facts(&rt.state);
        assert_eq!(said.last().unwrap(), &("Clean does".to_owned(), steps.join("\n")));
        // The chevron closes the row.
        click(&mut rt, &format!("{TABLE}/toggle/0"));
        assert_eq!(rt.state.cleaner.table.as_ref().unwrap().len(), 2);
    }
}
