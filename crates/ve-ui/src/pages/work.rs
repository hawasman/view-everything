//! Work (#100, #101): every Task, running and recently finished, with its progress, Cancel,
//! Retry, and the Paused state with Run anyway; every Location and its state on the shared
//! table; and agents' Proposals. A Proposal opens to show its agent, reason and every path with
//! its size; rows can be unticked, then Apply (checked against the Index again and confirmed, as
//! `ve proposals --apply` does, through the same Engine call) or Dismiss (the agent reads
//! dismissed).
//!
//! The Locations and Proposals are read off the UI thread (the Locations take the Index's read
//! lock), every second while the page shows and every few seconds otherwise (the rail's Work
//! block counts Paused Tasks and waiting Proposals). Checking, applying and dismissing run off
//! the UI thread too: Apply waits for its Trash or Clean Task.

mod model;

use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use rune::{Cx, El, Tx, Waker, col, el, row, text};
use ve_engine::format::size;
use ve_engine::proposals::{Change, Check, Proposal, Status};
use ve_engine::ui::{Page, Selection};

pub use model::rail_tasks;
use model::{Confirm, LocationRow, Review, Snapshot, TaskRow, Tone};

use super::PageDef;
use crate::controls;
use crate::state::State;
use crate::table::{self, Column, Rows, Sort, Table};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, caption};

pub const PAGE: PageDef = PageDef {
    page: Page::Work,
    title: "Work",
    rail: None,
    group: None,
    has_query: false,
    foot: true,
    shown: super::always,
    view,
    lane: None,
    facts: Some(facts),
    inspector_body: None,
};

/// How often the page is read again while it shows, and otherwise (for the rail).
const SHOWN_EVERY: Duration = Duration::from_secs(1);
const HIDDEN_EVERY: Duration = Duration::from_secs(4);

const fn column(title: &'static str, width: Option<f32>, end: bool, bar: bool) -> Column {
    Column { title, width, end, bar }
}

const LOCATIONS: &[Column] = &[column("Location", None, false, false), column("State", Some(170.0), false, false)];

const PROPOSED: &[Column] = &[
    column("Ticked", Some(80.0), false, false),
    column("Path", None, false, false),
    column("Size", Some(120.0), true, true),
    column("Cleanup Rule", Some(160.0), false, false),
];
const PROPOSED_SIZE: usize = 2;

/// The page's state.
#[derive(Default)]
pub struct WorkState {
    pub snap: Snapshot,
    /// Whether a first reading arrived.
    pub loaded: bool,
    pub locations: Option<Table>,
    /// The Proposal open on the page, and its rows' table.
    pub review: Option<Review>,
    pub proposed: Option<Table>,
    /// The confirmation before Apply, once the Proposal was checked again.
    pub confirm: Option<Confirm>,
    /// What runs off the UI thread now: "Checking…", "Applying…", "Dismissing…".
    pub busy: Option<&'static str>,
    /// What the last answer did, or why it could not.
    pub note: Option<String>,
    asked: Option<Instant>,
    fetching: bool,
}

impl WorkState {
    /// The open dialog, for `ve ui status`.
    pub fn open_dialog(&self) -> Option<&'static str> {
        self.confirm.as_ref().map(|_| "Apply Proposal")
    }

    /// Shows a reading: the Locations' table keeps its sort and selection.
    pub fn show(&mut self, snap: Snapshot) {
        self.loaded = true;
        if self.locations.is_none() || snap.locations != self.snap.locations {
            let rows = Arc::new(LocationRows(Arc::new(snap.locations.clone())));
            match &mut self.locations {
                Some(t) => t.set_rows(rows),
                None => self.locations = Some(Table::new("work/locations", LOCATIONS, rows)),
            }
        }
        // An open Proposal another client answered closes.
        if let Some(r) = &self.review
            && !snap.pending().any(|p| p.id == r.proposal.id)
            && self.busy.is_none()
        {
            let answered = snap.proposals.iter().find(|p| p.id == r.proposal.id);
            self.note = Some(match answered {
                Some(p) => format!("Proposal {} was answered: {}", p.id, model::answered(p)),
                None => format!("Proposal {} is no longer kept", r.proposal.id),
            });
            self.close_review();
        }
        self.snap = snap;
    }

    /// Opens `proposal` on the page, every row ticked.
    pub fn open(&mut self, proposal: Proposal) {
        let review = Review::new(proposal);
        let mut t = Table::new("work/proposed", PROPOSED, ProposedRows::new(review.clone())).with_hooks(table::Hooks {
            activate: Some(|s, id, _| toggle(s, &[id])),
            ..Default::default()
        });
        t.sort_by(Sort {
            col: PROPOSED_SIZE,
            descending: true,
        });
        self.review = Some(review);
        self.proposed = Some(t);
        self.confirm = None;
        self.note = None;
    }

    fn close_review(&mut self) {
        self.review = None;
        self.proposed = None;
        self.confirm = None;
    }
}

/// Closes the open Proposal, and takes its rows out of the Inspector.
fn close(s: &mut State) {
    let rows = s.work.review.as_ref().map(|r| &r.proposal.rows);
    let shown = s.selection.as_ref().filter(|x| x.kind == "Entry");
    if let (Some(rows), Some(sel)) = (rows, shown)
        && rows.iter().any(|r| r.path.display().to_string() == sel.id)
    {
        s.selection = None;
    }
    s.work.close_review();
}

/// Ticks or unticks the rows `ids` of the open Proposal.
fn toggle(s: &mut State, ids: &[u32]) {
    let me = &mut s.work;
    // What is being applied stays as it was confirmed.
    if me.busy.is_some() {
        return;
    }
    let Some(review) = &mut me.review else { return };
    review.toggle(ids);
    if let Some(t) = &mut me.proposed {
        t.set_rows(ProposedRows::new(review.clone()));
    }
}

/// What came back from a thread: a reading, or an answer to the open Proposal.
enum Answer {
    /// The thread could not start.
    Failed(String),
    Checked(Result<Check, String>),
    Applied(Result<Proposal, String>),
    Dismissed(Result<Proposal, String>),
}

static FETCHED: Mutex<Option<Snapshot>> = Mutex::new(None);
static ANSWER: Mutex<Option<Answer>> = Mutex::new(None);
static WAKER: OnceLock<Waker> = OnceLock::new();

/// `AppSpec::setup` (through `hooks`): the waker the reads and answers call.
pub fn setup(waker: Waker) {
    let _ = WAKER.set(waker);
}

fn wake() {
    if let Some(w) = WAKER.get() {
        w();
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Runs `work` on a thread of its own and hands its answer to the next `poll`.
fn later(name: &str, work: impl FnOnce() -> Answer + Send + 'static) {
    let spawned = thread::Builder::new().name(name.into()).spawn(move || {
        let answer = work();
        *ANSWER.lock().unwrap_or_else(|e| e.into_inner()) = Some(answer);
        wake();
    });
    if let Err(e) = spawned {
        *ANSWER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Answer::Failed(e.to_string()));
    }
}

/// `AppSpec::poll` (through `hooks`): reads the page again off the UI thread when due, and
/// shows what came back.
pub fn poll(s: &mut State) -> bool {
    let mut changed = false;
    if let Some(answer) = ANSWER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        answered(s, answer);
        changed = true;
    }
    let Some(engine) = s.engine.clone() else {
        return changed;
    };
    let every = if s.page == Page::Work { SHOWN_EVERY } else { HIDDEN_EVERY };
    let me = &mut s.work;
    if let Some(snap) = FETCHED.lock().unwrap_or_else(|e| e.into_inner()).take() {
        me.fetching = false;
        if !me.loaded || snap != me.snap {
            let tasks = snap.running.iter().map(|t| t.label.clone()).collect();
            crate::tray::show_work(tasks, snap.paused() > 0, snap.pending().count());
            me.show(snap);
            changed = true;
        }
    }
    if !me.fetching && me.asked.is_none_or(|at| at.elapsed() >= every) {
        me.asked = Some(Instant::now());
        me.fetching = true;
        let mounted = s.reading.settings.mounted.clone().unwrap_or_default();
        let settings = s.settings.settings.clone();
        let read = move || {
            let snap = Snapshot::read(&engine, &mounted, &settings, now());
            *FETCHED.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
            wake();
        };
        if thread::Builder::new().name("ve-work".into()).spawn(read).is_err() {
            s.work.fetching = false;
        }
    }
    changed
}

/// Shows what a check, Apply or Dismiss answered.
fn answered(s: &mut State, answer: Answer) {
    let me = &mut s.work;
    me.busy = None;
    let open = me.review.as_ref().map(|r| r.proposal.id);
    match answer {
        Answer::Checked(Ok(check)) => match &me.review {
            Some(review) if review.proposal.id == check.proposal.id => me.confirm = Some(Confirm::new(check, review)),
            _ => {}
        },
        Answer::Applied(Ok(p)) => {
            me.note = Some(model::applied_note(&p));
            if open == Some(p.id) {
                close(s);
            }
        }
        Answer::Dismissed(Ok(p)) => {
            me.note = Some(format!("Dismissed Proposal {} from {}: nothing moved.", p.id, p.agent));
            if open == Some(p.id) {
                close(s);
            }
        }
        Answer::Failed(e) | Answer::Checked(Err(e)) | Answer::Applied(Err(e)) | Answer::Dismissed(Err(e)) => me.note = Some(e),
    }
    // The next poll reads the Proposals again.
    s.work.asked = None;
}

/// Apply: checks the open Proposal against the Index again, then asks (the dialog).
fn check(s: &mut State) {
    let (Some(engine), Some(review)) = (s.engine.clone(), &s.work.review) else {
        return;
    };
    let id = review.proposal.id;
    s.work.busy = Some("Checking the Proposal again…");
    s.work.note = None;
    later("ve-work-check", move || Answer::Checked(engine.proposals().check(id, now())));
}

/// The dialog's Move to Trash or Clean: applies the confirmed rows, through the Engine call
/// `ve proposals --apply` reaches over the socket.
fn apply(s: &mut State) {
    let (Some(engine), Some(confirm)) = (s.engine.clone(), s.work.confirm.take()) else {
        return;
    };
    let id = confirm.check.proposal.id;
    s.work.busy = Some("Applying…");
    later("ve-work-apply", move || {
        Answer::Applied(engine.proposals().apply(id, &confirm.paths, now()))
    });
}

fn dismiss(s: &mut State) {
    let (Some(engine), Some(review)) = (s.engine.clone(), &s.work.review) else {
        return;
    };
    let id = review.proposal.id;
    s.work.busy = Some("Dismissing…");
    s.work.note = None;
    later("ve-work-dismiss", move || Answer::Dismissed(engine.proposals().dismiss(id, now())));
}

fn hashed(key: &str) -> u64 {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

/// The Locations' rows: row `id` is `rows[id]`.
struct LocationRows(Arc<Vec<LocationRow>>);

impl Rows for LocationRows {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let r = &self.0[id as usize];
        match col {
            0 => Cow::Borrowed(&r.name),
            _ if !r.online && r.state == "Offline" => Cow::Borrowed("Offline Volume"),
            _ if !r.online => Cow::Owned(format!("{} · Offline Volume", r.state)),
            _ => Cow::Borrowed(&r.state),
        }
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let rows = &self.0;
        let mut ids: Vec<u32> = (0..rows.len() as u32).collect();
        ids.sort_by(|&a, &b| {
            let (a, b) = (&rows[a as usize], &rows[b as usize]);
            let o = match col {
                0 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                // Those that need a look first.
                _ => a.healthy.cmp(&b.healthy).then_with(|| a.state.cmp(&b.state)),
            };
            if descending { o.reverse() } else { o }
        });
        ids
    }

    fn inspect(&self, id: u32) -> Selection {
        let r = &self.0[id as usize];
        Selection {
            kind: "Location",
            id: r.identity.clone(),
            name: r.name.clone(),
        }
    }

    fn same(&self, id: u32) -> u64 {
        hashed(&self.0[id as usize].identity)
    }
}

/// The open Proposal's rows: row `id` is `proposal.rows[id]`; the largest size, for the bars.
struct ProposedRows(Review, u64);

impl ProposedRows {
    fn new(review: Review) -> Arc<ProposedRows> {
        let largest = review.proposal.rows.iter().map(|r| r.on_disk_size).max().unwrap_or(0);
        Arc::new(ProposedRows(review, largest))
    }
}

impl Rows for ProposedRows {
    fn len(&self) -> usize {
        self.0.proposal.rows.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let r = &self.0.proposal.rows[id as usize];
        match col {
            0 => Cow::Borrowed(if self.0.ticked[id as usize] { "Yes" } else { "Left out" }),
            1 => r.path.to_string_lossy(),
            2 => Cow::Owned(size(r.on_disk_size)),
            _ => Cow::Borrowed(r.rule.as_deref().unwrap_or("")),
        }
    }

    fn bar(&self, id: u32) -> f32 {
        match self.1 {
            0 => 0.0,
            n => self.0.proposal.rows[id as usize].on_disk_size as f32 / n as f32,
        }
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let rows = &self.0.proposal.rows;
        let mut ids: Vec<u32> = (0..rows.len() as u32).collect();
        ids.sort_by(|&a, &b| {
            let (ra, rb) = (&rows[a as usize], &rows[b as usize]);
            let o = match col {
                0 => self.0.ticked[a as usize].cmp(&self.0.ticked[b as usize]),
                2 => ra.on_disk_size.cmp(&rb.on_disk_size),
                3 => ra.rule.cmp(&rb.rule),
                _ => std::cmp::Ordering::Equal,
            }
            .then_with(|| ra.path.cmp(&rb.path));
            if descending { o.reverse() } else { o }
        });
        ids
    }

    fn inspect(&self, id: u32) -> Selection {
        let r = &self.0.proposal.rows[id as usize];
        Selection {
            kind: "Entry",
            id: r.path.display().to_string(),
            name: r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }
}

fn facts(s: &State) -> Vec<(String, String)> {
    let Some(sel) = &s.selection else {
        return Vec::new();
    };
    let fact = |label: &str, value: String| (label.to_owned(), value);
    let snap = &s.work.snap;
    match sel.kind {
        "Task" => {
            let Some(t) = snap.running.iter().chain(&snap.finished).find(|t| t.id.to_string() == sel.id) else {
                return Vec::new();
            };
            let state = match (t.mark().0, t.paused) {
                ("", true) => ve_engine::tasks::PAUSED,
                ("", false) => "Running",
                (mark, _) => mark,
            };
            let mut facts = vec![
                fact("State", state.to_owned()),
                fact("Kind", t.kind.to_owned()),
                fact("Started by", t.started_by.to_owned()),
                fact("Priority", if t.background { "Background" } else { "Normal" }.to_owned()),
                fact("Time", model::duration_text(t.elapsed)),
            ];
            facts.extend(t.progress().map(|p| fact("Progress", p)));
            if let (_, note) = t.mark()
                && !note.is_empty()
            {
                facts.push(fact("Outcome", note.to_owned()));
            }
            facts
        }
        "Location" => {
            let Some(l) = snap.locations.iter().find(|l| l.identity == sel.id) else {
                return Vec::new();
            };
            vec![
                fact("State", l.state.clone()),
                fact("Volume", if l.online { "Online" } else { "Offline Volume" }.to_owned()),
            ]
        }
        _ => Vec::new(),
    }
}

fn view(s: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    let me = &s.work;
    let head = col()
        .key("work/head")
        .w_full()
        .gap(theme::TIGHT)
        .child(widgets::page_title(PAGE.title, p))
        .child(caption(&me.snap.facts(), p).key("work/facts"));
    let mut page = col().key("page/work").w_full().grow(1.0).min_h(0.0).gap(theme::GAP).child(head);
    if let Some(note) = &me.note {
        page = page.child(text(note.as_str()).key("work/note").w_full().wrap().font(theme::BODY).color(p.text));
    }
    if let Some(busy) = me.busy {
        page = page.child(caption(busy, p).key("work/busy"));
    }
    if let Some(review) = &me.review {
        page = page.child(review_view(s, review, p));
        if let Some(confirm) = &me.confirm {
            page = page.child(dialog(confirm, cx.window_size(), p));
        }
        return page;
    }
    if let Some(proposals) = proposals_view(&me.snap, s.reading.now, p) {
        page = page.child(proposals);
    }
    let tasks = col()
        .key("work/tasks")
        .grow(3.0)
        .min_w(0.0)
        .h_full()
        .gap(theme::TIGHT)
        .scroll(rune::ScrollSpec::default())
        .child(tasks_view(s, p));
    let locations = col()
        .key("work/locations")
        .grow(2.0)
        .min_w(0.0)
        .h_full()
        .gap(theme::INNER)
        .child(text("Locations").font(theme::SECTION).color(p.text))
        .child(if me.snap.locations.is_empty() {
            caption(if me.loaded { "No Locations are indexed yet" } else { "Reading…" }, p)
        } else {
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(table::view(s, |s| s.work.locations.as_ref(), |s| s.work.locations.as_mut(), p))
        });
    page.child(
        row()
            .key("work/body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(theme::PAD)
            .items_start()
            .child(tasks)
            .child(locations),
    )
}

/// The Proposals waiting, each with Review, and the last answered ones.
fn proposals_view(snap: &Snapshot, now: i64, p: &Palette) -> Option<El> {
    if snap.proposals.is_empty() {
        return None;
    }
    let mut c = col()
        .key("work/proposals")
        .w_full()
        .gap(theme::INNER)
        .child(text("Proposals").font(theme::SECTION).color(p.text));
    for proposal in snap.pending() {
        let id = proposal.id;
        let left = (proposal.lapses_at - now).max(0) as u64;
        let lapses = if left < 3600 {
            format!("{} min", left.div_ceil(60))
        } else {
            format!("{} h", left.div_ceil(3600))
        };
        c = c.child(
            row()
                .key(format!("work/proposal/{id}"))
                .w_full()
                .padding(theme::INNER)
                .gap(theme::GAP)
                .center_y()
                .radius(theme::RADIUS_CARD)
                .fill(p.surface)
                .border(1.0, p.border)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(theme::TIGHT)
                        .child(
                            text(format!("{} proposes: {}", proposal.agent, model::asks(proposal)))
                                .font(theme::BODY_STRONG)
                                .color(p.warning),
                        )
                        .child(text(proposal.reason.as_str()).w_full().wrap().font(theme::BODY).color(p.text))
                        .child(caption(&format!("Proposal {id} · lapses unanswered in {lapses}"), p)),
                )
                .child(widgets::button(
                    &format!("work/proposal/{id}/review"),
                    "Review",
                    Kind::Secondary,
                    false,
                    p,
                    move |s: &mut State, _: &mut Tx| {
                        let found = s.work.snap.pending().find(|p| p.id == id).cloned();
                        if let Some(found) = found {
                            s.work.open(found);
                        }
                    },
                )),
        );
    }
    for proposal in snap.proposals.iter().filter(|p| p.status != Status::Pending).take(3) {
        c = c.child(
            caption(
                &format!(
                    "Proposal {} from {}: {} · {}",
                    proposal.id,
                    proposal.agent,
                    model::asks(proposal),
                    model::answered(proposal)
                ),
                p,
            )
            .key(format!("work/proposal/{}", proposal.id)),
        );
    }
    Some(c)
}

/// The open Proposal: its agent and reason, every path with its size, and its answers.
fn review_view(s: &State, review: &Review, p: &Palette) -> El {
    let proposal = &review.proposal;
    let (n, bytes) = review.ticked_total();
    let selected: Vec<u32> = s.work.proposed.as_ref().map(|t| t.selected_ids().collect()).unwrap_or_default();
    let busy = s.work.busy.is_some() || s.engine.is_none();
    let tick_label = if review.would_tick(&selected) { "Tick" } else { "Untick" };
    let apply_label = match proposal.change {
        Change::Trash => "Apply: move to Trash…",
        Change::Clean => "Apply: Clean…",
    };
    let buttons = row()
        .key("work/review/buttons")
        .w_full()
        .gap(theme::INNER)
        .center_y()
        .child(widgets::button(
            "work/review/back",
            "Back",
            Kind::Ghost,
            s.work.busy.is_some(),
            p,
            |s: &mut State, _: &mut Tx| close(s),
        ))
        .child(widgets::button(
            "work/review/tick",
            tick_label,
            Kind::Secondary,
            selected.is_empty() || busy,
            p,
            |s: &mut State, _: &mut Tx| {
                let ids: Vec<u32> = s.work.proposed.as_ref().map(|t| t.selected_ids().collect()).unwrap_or_default();
                toggle(s, &ids);
            },
        ))
        .child(caption(
            &format!(
                "{n} of {} ticked, {} · double-click or Enter ticks a row",
                model::rows_counted(proposal.change, proposal.rows.len()),
                size(bytes)
            ),
            p,
        ))
        .child(el().grow(1.0))
        .child(widgets::button(
            "work/review/dismiss",
            "Dismiss",
            Kind::Secondary,
            busy,
            p,
            |s: &mut State, _: &mut Tx| dismiss(s),
        ))
        .child(widgets::button(
            "work/review/apply",
            apply_label,
            // The open dialog's button is the one primary while it asks.
            if s.work.confirm.is_some() { Kind::Secondary } else { Kind::Primary },
            busy || n == 0,
            p,
            |s: &mut State, _: &mut Tx| check(s),
        ));
    col()
        .key("work/review")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(theme::GAP)
        .child(
            col()
                .w_full()
                .gap(theme::TIGHT)
                .child(
                    text(format!("Proposal {} from {}", proposal.id, proposal.agent))
                        .key("work/review/title")
                        .font(theme::SECTION)
                        .color(p.text),
                )
                .child(caption(&model::asks(proposal), p))
                .child(
                    text(proposal.reason.as_str())
                        .key("work/review/reason")
                        .w_full()
                        .wrap()
                        .font(theme::BODY)
                        .color(p.text),
                ),
        )
        .child(buttons)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(table::view(s, |s| s.work.proposed.as_ref(), |s| s.work.proposed.as_mut(), p)),
        )
}

/// The confirmation before Apply.
fn dialog(confirm: &Confirm, window: (f32, f32), p: &Palette) -> El {
    let (title, ok, words) = confirm.words();
    let body = text(words)
        .key("work/confirm/words")
        .w_full()
        .wrap()
        .font(theme::BODY)
        .color(p.text);
    let footer = controls::confirm_footer(
        "work/confirm",
        ok,
        confirm.paths.is_empty(),
        p,
        |s: &mut State, _: &mut Tx| s.work.confirm = None,
        |s: &mut State, _: &mut Tx| apply(s),
    );
    controls::dialog("work/confirm", &title, body, footer, window, p, |s: &mut State| {
        s.work.confirm = None
    })
}

/// The Tasks: running ones (progress, Paused with Run anyway, Cancel), then finished ones.
fn tasks_view(s: &State, p: &Palette) -> El {
    let snap = &s.work.snap;
    let mut c = col().key("work/task-list").w_full().gap(theme::TIGHT);
    if snap.running.is_empty() && snap.finished.is_empty() {
        let why = if s.work.loaded || s.engine.is_none() {
            "Nothing has run yet. Syncs, searches, Clean and Trash show here."
        } else {
            "Reading…"
        };
        return c
            .child(text("Tasks").font(theme::SECTION).color(p.text))
            .child(caption(why, p).key("work/tasks/empty"));
    }
    let chosen = |id: u64| s.selection.as_ref().is_some_and(|x| x.kind == "Task" && x.id == id.to_string());
    if !snap.running.is_empty() {
        c = c.child(text("Running").font(theme::SECTION).color(p.text));
    }
    for t in &snap.running {
        c = c.child(running_row(t, chosen(t.id), p));
    }
    if !snap.finished.is_empty() {
        c = c
            .child(el().h(theme::GAP))
            .child(text("Finished").font(theme::SECTION).color(p.text));
    }
    for t in &snap.finished {
        c = c.child(finished_row(t, chosen(t.id), p));
    }
    c
}

/// A Task's row: a click puts it in the Inspector.
fn task_row(t: &TaskRow, chosen: bool, p: &Palette) -> El {
    let (id, name) = (t.id, t.label.clone());
    let r = col()
        .key(format!("work/task/{id}"))
        .w_full()
        .padding(theme::INNER)
        .gap(theme::TIGHT)
        .radius(theme::RADIUS_CONTROL)
        .hover(p.active)
        .on_press(move |s: &mut State| {
            s.selection = Some(Selection {
                kind: "Task",
                id: id.to_string(),
                name: name.clone(),
            });
        });
    if chosen { r.fill(p.active) } else { r }
}

fn running_row(t: &TaskRow, chosen: bool, p: &Palette) -> El {
    let id = t.id;
    let mut top = row()
        .w_full()
        .gap(theme::INNER)
        .center_y()
        .child(text(t.label.as_str()).font(theme::BODY).color(p.text).grow(1.0).min_w(0.0))
        .child(caption(t.started_by, p))
        .child(caption(&model::duration_text(t.elapsed), p));
    if t.cancellable {
        top = top.child(widgets::button(
            &format!("work/task/{id}/cancel"),
            if t.cancelling { "Cancelling…" } else { "Cancel" },
            Kind::Secondary,
            t.cancelling,
            p,
            move |s: &mut State, _: &mut Tx| {
                if let Some(e) = &s.engine {
                    e.shared.tasks.cancel(id);
                }
            },
        ));
    }
    let mut r = task_row(t, chosen, p).child(top);
    if let Some(f) = t.fraction() {
        r = r.child(
            row()
                .w_full()
                .h(theme::TIGHT)
                .radius(theme::TIGHT / 2.0)
                .fill(p.rule)
                .clip_x()
                .child(el().h_full().w_frac(f).fill(if t.paused { p.muted } else { p.accent })),
        );
    }
    match t.progress() {
        Some(progress) => r = r.child(caption(&progress, p)),
        None if !t.paused => r = r.child(caption("Working…", p)),
        None => {}
    }
    // Paused: the bar keeps its place, with why and the way out under it.
    if t.paused {
        r = r.child(
            row()
                .key(format!("work/task/{id}/paused"))
                .w_full()
                .gap(theme::INNER)
                .center_y()
                .child(text(ve_engine::tasks::PAUSED).font(theme::BODY).color(p.warning).grow(1.0))
                .child(widgets::button(
                    &format!("work/task/{id}/run-anyway"),
                    "Run anyway",
                    Kind::Secondary,
                    false,
                    p,
                    move |s: &mut State, _: &mut Tx| {
                        if let Some(e) = &s.engine {
                            e.shared.tasks.run_anyway(id);
                        }
                        s.work.asked = None;
                    },
                )),
        );
    }
    r
}

fn finished_row(t: &TaskRow, chosen: bool, p: &Palette) -> El {
    let id = t.id;
    let (mark, note) = t.mark();
    // Grey for what went fine; colour only on the Task that needs a look.
    let tone = if mark == "Failed" { p.warning } else { p.muted };
    let mut top = row()
        .w_full()
        .gap(theme::INNER)
        .center_y()
        .child(text(mark).w(72.0).font(theme::BODY_STRONG).color(tone))
        .child(text(t.label.as_str()).font(theme::BODY).color(p.text).grow(1.0).min_w(0.0))
        .child(caption(t.started_by, p))
        .child(caption(&model::duration_text(t.elapsed), p));
    if t.retry {
        top = top.child(widgets::button(
            &format!("work/task/{id}/retry"),
            "Retry",
            Kind::Secondary,
            false,
            p,
            move |s: &mut State, _: &mut Tx| {
                let Some(engine) = s.engine.clone() else { return };
                // The retry may start work at once: off the UI thread.
                let _ = thread::Builder::new().name("ve-work-retry".into()).spawn(move || {
                    if let Some(retry) = engine.shared.tasks.find(id).and_then(|t| t.retry) {
                        retry();
                    }
                });
            },
        ));
    }
    let r = task_row(t, chosen, p).child(top);
    if note.is_empty() {
        r
    } else {
        r.child(text(note).w_full().wrap().font(theme::SMALL).color(p.muted))
    }
}

/// The `work` scene: a running Sync, a Paused Catch-up, finished Tasks, Locations, and a
/// Proposal waiting.
pub fn scene(s: &mut State) {
    use std::path::PathBuf;
    use ve_engine::proposals::Row;
    use ve_engine::tasks::Outcome;
    let task = |id: u64, kind: &'static str, label: &str, by: &'static str, secs: u64| TaskRow {
        id,
        kind,
        label: label.to_owned(),
        started_by: by,
        elapsed: Duration::from_secs(secs),
        done: 0,
        total: None,
        unit: "",
        cancellable: false,
        cancelling: false,
        paused: false,
        outcome: None,
        retry: false,
        background: by == "Started by the app",
    };
    let app = "Started by the app";
    let you = "Started by you";
    let running = vec![
        TaskRow {
            done: 412_904,
            total: Some(1_204_000),
            unit: "Entries read",
            cancellable: true,
            ..task(14, "Sync", "Sync /home", you, 48)
        },
        TaskRow {
            done: 88_120,
            unit: "Entries read",
            cancellable: true,
            paused: true,
            ..task(15, "Catch-up", "Catch-up /mnt/data", app, 312)
        },
    ];
    let finished = vec![
        TaskRow {
            outcome: Some(Outcome::Done("Moved 3 items to the Trash".into())),
            ..task(13, "Trash", "Move 3 items to the Trash", you, 2)
        },
        TaskRow {
            outcome: Some(Outcome::Failed("permission denied: /mnt/backup".into())),
            retry: true,
            ..task(12, "Sync", "Sync /mnt/backup", app, 7)
        },
        TaskRow {
            outcome: Some(Outcome::Cancelled),
            ..task(11, "Duplicate search", "Duplicate search", you, 95)
        },
    ];
    let location = |identity: &str, name: &str, state: &str, tone: Tone, online: bool| LocationRow {
        identity: identity.to_owned(),
        name: name.to_owned(),
        state: state.to_owned(),
        tone,
        online,
        healthy: online && tone != Tone::Warning,
    };
    let locations = vec![
        location("uuid:root", "/", "Live", Tone::Muted, true),
        location("uuid:home", "/home", "Syncing", Tone::Strong, true),
        location("uuid:data", "Data", "Synced 6 min ago", Tone::Muted, true),
        location("uuid:usb", "USB stick", "Offline", Tone::Muted, false),
    ];
    let now = s.reading.now;
    let mib = 1_048_576;
    let entry = |path: &str, bytes: u64, is_dir: bool| Row {
        path: PathBuf::from(path),
        is_dir,
        on_disk_size: bytes,
        modified: 0,
        rule: None,
        command: None,
    };
    let pending = Proposal {
        id: 3,
        agent: "disk-helper".into(),
        change: Change::Trash,
        reason: "These installers were downloaded over a year ago and the programs are installed.".into(),
        submitted_at: now - 600,
        lapses_at: now - 600 + 86_400,
        status: Status::Pending,
        answered_at: None,
        rows: vec![
            entry("/home/user/Downloads/blender-4.1.tar.xz", 310 * mib, false),
            entry("/home/user/Downloads/resolve_19_linux.zip", 2_840 * mib, false),
            entry("/home/user/Downloads/old-isos", 9_600 * mib, true),
        ],
        outcome: None,
    };
    let dismissed = Proposal {
        id: 2,
        status: Status::Dismissed,
        answered_at: Some(now - 3600),
        reason: "Old logs".into(),
        rows: vec![entry("/home/user/.cache/old.log", 12 * mib, false)],
        ..pending.clone()
    };
    s.reading.tasks_running = running.len();
    s.reading.locations = locations.len();
    s.reading.offline = 1;
    s.work.show(Snapshot {
        running,
        finished,
        locations,
        proposals: vec![pending, dismissed],
    });
}

/// The `work-proposal` scene: the waiting Proposal open, one row unticked.
pub fn scene_proposal(s: &mut State) {
    scene(s);
    let found = s.work.snap.pending().next().cloned();
    if let Some(found) = found {
        s.work.open(found);
    }
    toggle(s, &[0]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hooks, keys, shell};
    use rune::{App as RuneApp, AppSpec, Env, Runtime};

    fn runtime(set: fn(&mut State)) -> Runtime<State> {
        let spec = AppSpec {
            poll: Some(hooks::poll),
            ..AppSpec::new("work", theme::WINDOW, State::default, shell::view)
        };
        let mut rt = RuneApp::new(spec)
            .on_key_capture(keys::capture)
            .init(move || {
                let mut s = State {
                    page: Page::Work,
                    ..State::default()
                };
                set(&mut s);
                s
            })
            .headless_runtime(
                theme::WINDOW,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
        for i in 0..30 {
            rt.frame(0.016 * f64::from(i));
        }
        rt
    }

    #[test]
    fn a_paused_task_shows_why_and_run_anyway() {
        let rt = runtime(scene);
        assert!(rt.find("work/task/15/paused").is_some());
        assert!(rt.find("work/task/15/run-anyway").is_some());
        assert!(rt.find("work/task/14/run-anyway").is_none(), "a running Task is not Paused");
        assert!(rt.find("work/task/12/retry").is_some());
        assert!(rt.find("work/proposal/3/review").is_some());
    }

    #[test]
    fn review_opens_the_proposal_with_every_row_ticked() {
        let mut rt = runtime(scene);
        rt.click("work/proposal/3/review");
        rt.frame(1.0);
        let review = rt.state.work.review.as_ref().expect("open");
        assert_eq!(review.ticked, [true, true, true]);
        assert!(rt.find("work/review/apply").is_some());
        assert!(rt.find("work/proposed/r0").is_some(), "its rows are on the table");
    }

    /// The scene's Proposal, with Apply's confirmation open over it.
    fn confirming(s: &mut State) {
        scene_proposal(s);
        let review = s.work.review.as_ref().expect("the scene opens a Proposal");
        let check = Check {
            proposal: review.proposal.clone(),
            keep: review.proposal.rows.clone(),
            dropped: Vec::new(),
        };
        s.work.confirm = Some(Confirm::new(check, review));
    }

    fn press(rt: &mut Runtime<State>, key: rune::Key, mods: rune::Mods) {
        rt.key(rune::KeyEvent { key, mods });
        rt.frame(1.0);
    }

    #[test]
    fn the_confirmation_takes_the_keys_and_the_window_behind_is_inert() {
        let ctrl = rune::Mods {
            cmd: true,
            ctrl: true,
            ..rune::Mods::default()
        };
        let mut rt = runtime(confirming);
        press(&mut rt, rune::Key::Command('1'), ctrl);
        assert_eq!(rt.state.page, Page::Work, "Ctrl+1 waits while the dialog is open");
        assert!(rt.state.work.confirm.is_some());
        // Return presses the default button, Move to Trash, from wherever focus is.
        press(&mut rt, rune::Key::Enter, rune::Mods::default());
        assert!(rt.state.work.confirm.is_none(), "Return confirms");

        let mut rt = runtime(confirming);
        press(&mut rt, rune::Key::Escape, rune::Mods::default());
        assert!(rt.state.work.confirm.is_none(), "Esc cancels");
        assert!(rt.state.work.review.is_some(), "Esc closes the dialog only");

        let mut rt = runtime(confirming);
        press(&mut rt, rune::Key::Tab, rune::Mods::default());
        assert!(rt.state.work.confirm.is_some(), "Tab moves focus only");
        press(&mut rt, rune::Key::Text(" ".into()), rune::Mods::default());
        assert!(rt.state.work.confirm.is_none(), "Space presses the focused button");
    }

    #[test]
    fn a_proposal_answered_elsewhere_closes_with_a_note() {
        let mut s = State::default();
        scene_proposal(&mut s);
        let mut snap = s.work.snap.clone();
        snap.proposals[0].status = Status::Dismissed;
        s.work.show(snap);
        assert!(s.work.review.is_none());
        assert_eq!(s.work.note.as_deref(), Some("Proposal 3 was answered: Dismissed: nothing moved"));
    }
}
