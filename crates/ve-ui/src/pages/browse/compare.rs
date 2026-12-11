//! Compare with: Browse reads the Moment as the Snapshot nearest it, compares the Index with that
//! Snapshot off the UI thread (a Task the user can cancel), and keeps the comparison current while
//! the Index changes; the tree shows it as a Change column and `(removed)` rows. The Timeline
//! dock's lane on Browse has a tick per Snapshot, which moves the Moment to its day.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDate};
use rune::{El, Tx, col, el, row, text};
use ve_core::snapshot::{self, Comparison, Snapshot};
use ve_engine::tasks::{Outcome, TaskKind};
use ve_engine::timeline::Moment;
use ve_engine::ui::Command;
use ve_ui_model::compare::{moment_of, nearest_snapshot};

use crate::actions;
use crate::commands;
use crate::state::State;
use crate::theme::{self, Palette};

/// The least time between two recomputations while the Index keeps changing.
const REFRESH: Duration = Duration::from_secs(5);
/// How often the Snapshots on disk are listed again (the first Index save of a day stores one).
const DATES_EVERY: Duration = Duration::from_secs(30);
/// The lane's height: the ticks, then their dates.
const TICKS_H: f32 = 28.0;

#[derive(Default)]
pub struct CompareState {
    /// The Snapshot compared with: the one nearest the Moment.
    pub active: Option<NaiveDate>,
    /// Its Snapshot, read once.
    snapshot: Option<Arc<Snapshot>>,
    pub result: Option<Arc<Comparison>>,
    /// A comparison is running.
    working: bool,
    /// When the last one started.
    last: Option<Instant>,
    /// The dates that have a Snapshot, newest first.
    pub dates: Vec<NaiveDate>,
    dates_read: Option<Instant>,
    /// The Moment and Snapshot count Browse last mapped to a Snapshot.
    mapped: Option<(Moment, usize)>,
    /// The date a failed comparison's Retry asked for; taken at the next look.
    retry: Arc<Mutex<Option<NaiveDate>>>,
}

/// At the start of a frame on Browse: lists the Snapshots now and then, compares with the one
/// nearest the Moment when either changed, and recomputes a comparison the Index has moved past.
/// Returns whether the view must run again.
pub fn poll(s: &mut State) -> bool {
    let Some(engine) = s.engine.clone() else { return false };
    let c = &mut s.browse.compare;
    if c.dates_read.is_none_or(|at| at.elapsed() >= DATES_EVERY) {
        c.dates_read = Some(Instant::now());
        let shared = engine.shared.clone();
        actions::later(
            "snapshot dates",
            move || shared.snapshots_dir().map(|d| snapshot::list(&d)).unwrap_or_default(),
            |s, dates| s.browse.compare.dates = dates,
        );
    }
    let asked = c.retry.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(date) = asked {
        choose(s, Some(date));
        return true;
    }
    let c = &mut s.browse.compare;
    let key = (s.moment, c.dates.len());
    if c.mapped != Some(key) {
        c.mapped = Some(key);
        let wanted = nearest_snapshot(&c.dates, s.moment);
        if wanted != c.active {
            choose(s, wanted);
            return true;
        }
    }
    // The View follows the Index: its Filter's generation is the Index's, read without its lock.
    let c = &s.browse.compare;
    let stale = c
        .result
        .as_ref()
        .zip(s.browse.view.as_ref())
        .is_some_and(|(r, v)| r.generation() != v.filter.generation());
    if stale && c.last.is_none_or(|at| at.elapsed() >= REFRESH) {
        start(s, false);
    }
    false
}

/// Compares with the Snapshot of `date`, or stops comparing.
fn choose(s: &mut State, date: Option<NaiveDate>) {
    let c = &mut s.browse.compare;
    c.active = date;
    c.snapshot = None;
    if c.result.take().is_some() {
        s.browse.tree_stale = true;
    }
    start(s, true);
}

/// `user`: the comparison answers a choice the user made, so it is a Task they can see and
/// cancel; recomputing as the Index changes is quiet.
fn start(s: &mut State, user: bool) {
    let Some(engine) = s.engine.clone() else { return };
    let c = &mut s.browse.compare;
    let Some(date) = c.active else { return };
    if c.working {
        return;
    }
    c.working = true;
    c.last = Some(Instant::now());
    let known = c.snapshot.clone();
    let retry = c.retry.clone();
    let shared = engine.shared.clone();
    let task = user.then(|| shared.tasks.begin(TaskKind::Compare, format!("Compare with {date}"), true));
    let cancel = task.as_ref().map_or_else(|| Arc::new(AtomicBool::new(false)), |t| t.cancel_flag());
    actions::later(
        "compare",
        move || {
            let stop = || cancel.load(Ordering::Relaxed);
            let done = (|| {
                let snap = match known {
                    Some(snap) => snap,
                    None => {
                        let dir = shared.snapshots_dir().ok_or("no data folder")?;
                        let path = snapshot::path_for(&dir, date);
                        Arc::new(Snapshot::load(&path).map_err(|e| format!("Could not read the Snapshot of {date}: {e}"))?)
                    }
                };
                let comparison = snap
                    .compare_with(|| shared.index.read(), stop)
                    .ok_or_else(|| "cancelled".to_owned())?;
                Ok::<_, String>((snap, Arc::new(comparison)))
            })();
            (done, stop(), task)
        },
        move |s, (done, cancelled, task)| {
            let c = &mut s.browse.compare;
            c.working = false;
            // The choice changed while this ran: its answer is for something else.
            if c.active != Some(date) {
                if let Some(task) = task {
                    task.finish(Outcome::Cancelled);
                }
                start(s, true);
                return;
            }
            if cancelled {
                if let Some(task) = task {
                    task.finish(Outcome::Cancelled);
                }
                c.active = None;
                c.result = None;
                s.browse.tree_stale = true;
                return;
            }
            match done {
                Ok((snap, comparison)) => {
                    if let Some(task) = task {
                        task.finish(Outcome::Done(format!("Compared with {date}")));
                    }
                    c.snapshot = Some(snap);
                    c.result = Some(comparison);
                }
                Err(why) => {
                    if let Some(task) = task {
                        // The Tasks list runs Retry from anywhere; the comparison starts again at
                        // the next look.
                        task.set_retry(Arc::new(move || {
                            *retry.lock().unwrap_or_else(|e| e.into_inner()) = Some(date);
                            actions::wake();
                        }));
                        task.finish(Outcome::Failed(why.clone()));
                    }
                    c.active = None;
                    c.result = None;
                    actions::say(s, why);
                }
            }
            s.browse.tree_stale = true;
        },
    );
}

/// What the dock's row says on Browse: the Snapshot compared with, or how many there are.
pub fn context(s: &State) -> String {
    let c = &s.browse.compare;
    let comparing = if c.working { " · Comparing…" } else { "" };
    match (s.moment, c.active, c.dates.first()) {
        (Moment::At(_), Some(date), _) => format!("Snapshot {date}{comparing}"),
        (Moment::At(_), None, _) => "No Snapshot".to_owned(),
        (Moment::Live, _, Some(latest)) => format!("Snapshots {} · latest {latest}", c.dates.len()),
        (Moment::Live, _, None) => "Snapshots 0".to_owned(),
    }
}

/// Where a Snapshot's tick sits along the lane, 0 (the oldest) to 1 (today).
fn at(date: NaiveDate, oldest: NaiveDate, today: NaiveDate) -> f32 {
    let span = (today - oldest).num_days().max(1) as f32;
    ((date - oldest).num_days() as f32 / span).clamp(0.0, 1.0)
}

/// Browse's lane on the Timeline dock: a tick per Snapshot over the days they span; a tick moves
/// the Moment to its day, and the Snapshot compared with is marked.
pub fn lane(s: &State, p: &Palette) -> El {
    let c = &s.browse.compare;
    let Some(&oldest) = c.dates.last() else {
        return col()
            .key("dock/lane")
            .w_full()
            .gap(theme::TIGHT)
            .child(text(context(s).as_str()).key("dock/lane/context").font(theme::SMALL).color(p.muted))
            .child(
                row().w_full().h(TICKS_H).center_y().child(
                    text("No Snapshots yet: the first is taken once every Location has synced.")
                        .font(theme::SMALL)
                        .color(p.muted),
                ),
            );
    };
    let today = Local::now().date_naive().max(c.dates[0]);
    let mut ticks = el()
        .key("dock/lane/snapshots")
        .w_full()
        .h(TICKS_H)
        .on_layout_tx(|s: &mut State, [_, _, w, _], tx| {
            if s.browse.compare_lane_w == w {
                tx.live_only();
            } else {
                s.browse.compare_lane_w = w;
            }
        })
        .child(el().absolute(0.0, TICKS_H / 2.0).w_full().h(1.0).fill(p.border));
    let w = s.browse.compare_lane_w;
    for &date in &c.dates {
        let chosen = c.active == Some(date);
        let x = at(date, oldest, today) * (w - 12.0).max(0.0);
        let mark = if chosen { 24.0 } else { 18.0 };
        ticks = ticks.child(
            el().key(format!("dock/lane/snapshot/{date}"))
                .role("button")
                .label(format!("Snapshot {date}").as_str())
                .absolute(x, 0.0)
                .size(12.0, TICKS_H)
                .on_press(move |s: &mut State, _: &mut Tx| {
                    let _ = commands::run(s, Command::Moment(moment_of(date)));
                })
                .child(
                    el().absolute(5.0, (TICKS_H - mark) / 2.0)
                        .size(2.0, mark)
                        .fill(if chosen { p.accent } else { p.text }),
                ),
        );
    }
    col()
        .key("dock/lane")
        .w_full()
        .gap(theme::TIGHT)
        .child(text(context(s).as_str()).key("dock/lane/context").font(theme::SMALL).color(p.muted))
        .child(ticks)
        .child(
            row()
                .w_full()
                .child(text(oldest.to_string().as_str()).font(theme::SMALL).color(p.muted))
                .child(el().grow(1.0))
                .child(text("Today").font(theme::SMALL).color(p.muted)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_spread_from_the_oldest_snapshot_to_today() {
        let day = |d: &str| d.parse::<NaiveDate>().unwrap();
        let (oldest, today) = (day("2026-10-01"), day("2026-10-11"));
        assert_eq!(at(oldest, oldest, today), 0.0);
        assert_eq!(at(day("2026-10-06"), oldest, today), 0.5);
        assert_eq!(at(today, oldest, today), 1.0);
        // One Snapshot taken today: the span is a day, not none.
        assert_eq!(at(today, today, today), 0.0);
    }
}
