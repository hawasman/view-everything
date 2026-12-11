//! What the Work page shows, read off the UI thread: the Tasks (running and recently finished),
//! every Location and its state, and agents' Proposals. No toolkit here: the page draws it.

use std::time::Duration;

use ve_engine::Engine;
use ve_engine::format::{count, counted, size};
use ve_engine::proposals::{Change, Check, Proposal, Status};
use ve_engine::tasks::{Outcome, TaskInfo};
use ve_scan::VolumeInfo;
use ve_ui_model::locations;
use ve_ui_model::settings::Settings;

/// One Task as the page lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskRow {
    pub id: u64,
    pub kind: &'static str,
    pub label: String,
    /// "Started by you", "Started by the app".
    pub started_by: &'static str,
    pub elapsed: Duration,
    pub done: u64,
    pub total: Option<u64>,
    /// What `done` counts; empty when the Task counts nothing.
    pub unit: &'static str,
    pub cancellable: bool,
    pub cancelling: bool,
    /// Paused while the machine is busy; Run anyway lets it go on.
    pub paused: bool,
    /// Finished: how it ended.
    pub outcome: Option<Outcome>,
    /// Finished and failed with a Retry.
    pub retry: bool,
    /// Runs at background priority (the app started it).
    pub background: bool,
}

impl TaskRow {
    pub fn of(t: &TaskInfo) -> TaskRow {
        TaskRow {
            id: t.id,
            kind: t.kind.name(),
            label: t.label.clone(),
            started_by: t.started_by.text(),
            elapsed: t.elapsed,
            done: t.done,
            total: t.total,
            unit: t.kind.unit(),
            cancellable: t.cancellable,
            cancelling: t.cancelling,
            paused: t.paused,
            outcome: t.outcome.clone(),
            retry: t.retry.is_some(),
            background: t.background,
        }
    }

    /// "1,234 of 5,678 Entries read", "1,234 items", or nothing for a Task that counts nothing.
    pub fn progress(&self) -> Option<String> {
        match (self.total, self.unit) {
            (Some(n), unit) if n > 0 => Some(format!("{} of {} {unit}", count(self.done), count(n)).trim_end().to_owned()),
            (_, "") => None,
            (_, unit) => Some(format!("{} {unit}", count(self.done))),
        }
    }

    /// How far along, 0 to 1, when the total is known.
    pub fn fraction(&self) -> Option<f32> {
        self.total.filter(|&n| n > 0).map(|n| (self.done as f32 / n as f32).clamp(0.0, 1.0))
    }

    /// "Done", "Cancelled", "Failed": a finished Task's mark, and the note under it.
    pub fn mark(&self) -> (&'static str, &str) {
        match &self.outcome {
            Some(Outcome::Done(m)) => ("Done", m),
            Some(Outcome::Cancelled) => ("Cancelled", ""),
            Some(Outcome::Failed(m)) => ("Failed", m),
            None => ("", ""),
        }
    }
}

/// "450 ms", "12 s", "3 min 4 s": as rc.1 words a Task's time.
pub fn duration_text(d: Duration) -> String {
    let secs = d.as_secs();
    match secs {
        0 => format!("{} ms", d.as_millis()),
        1..60 => format!("{secs} s"),
        _ => format!("{} min {} s", secs / 60, secs % 60),
    }
}

/// How a Location's state is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// It needs a look (Failed).
    Warning,
    /// Syncing now.
    Strong,
    Muted,
}

/// One Location as the page lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct LocationRow {
    pub identity: String,
    pub name: String,
    /// "Live", "Synced 6 min ago", "Offline", "Failed: reason".
    pub state: String,
    pub tone: Tone,
    pub online: bool,
    pub healthy: bool,
}

impl LocationRow {
    fn of(r: &locations::Row, now: i64) -> LocationRow {
        let tone = match &r.state {
            locations::State::Failed(_) => Tone::Warning,
            s if !s.healthy() => Tone::Muted,
            _ if r.syncing => Tone::Strong,
            _ => Tone::Muted,
        };
        LocationRow {
            identity: r.identity.clone(),
            name: r.name.clone(),
            state: r.state.text(now),
            tone,
            online: r.online,
            healthy: r.state.healthy(),
        }
    }
}

/// One reading of what the page shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub running: Vec<TaskRow>,
    /// Newest first.
    pub finished: Vec<TaskRow>,
    pub locations: Vec<LocationRow>,
    /// Every kept Proposal, newest first.
    pub proposals: Vec<Proposal>,
}

impl Snapshot {
    /// Reads the Engine now. Takes the Index's read lock (the Locations): never on the UI thread.
    pub fn read(engine: &Engine, mounted: &[VolumeInfo], settings: &Settings, now: i64) -> Snapshot {
        let tasks = &engine.shared.tasks;
        Snapshot {
            running: tasks.running().iter().map(TaskRow::of).collect(),
            finished: tasks.finished().iter().map(TaskRow::of).collect(),
            locations: locations::rows(&engine.shared, mounted, settings, now)
                .iter()
                .map(|r| LocationRow::of(r, now))
                .collect(),
            proposals: engine.proposals().list(now),
        }
    }

    pub fn paused(&self) -> usize {
        self.running.iter().filter(|t| t.paused).count()
    }

    /// The Proposals waiting for the user, newest first.
    pub fn pending(&self) -> impl Iterator<Item = &Proposal> {
        self.proposals.iter().filter(|p| p.status == Status::Pending)
    }

    /// The line under the title: "1 running · 4 finished · 3 Locations · 1 Offline".
    pub fn facts(&self) -> String {
        let offline = self.locations.iter().filter(|l| !l.online).count();
        let mut facts = vec![format!("{} running", count(self.running.len() as u64))];
        let paused = self.paused();
        if paused > 0 {
            facts.push(format!("{} Paused", count(paused as u64)));
        }
        facts.push(format!("{} finished", count(self.finished.len() as u64)));
        facts.push(counted(self.locations.len() as u64, "Location"));
        facts.push(format!("{} Offline", count(offline as u64)));
        let pending = self.pending().count();
        if pending > 0 {
            facts.push(format!("{} waiting", counted(pending as u64, "Proposal")));
        }
        facts.join(" · ")
    }
}

/// The rail's Tasks line: "No Tasks running", "2 Tasks running", "1 Task running, 1 Paused".
pub fn rail_tasks(running: usize, paused: usize) -> String {
    let working = running.saturating_sub(paused);
    match (working, paused) {
        (0, 0) => "No Tasks running".to_owned(),
        (n, 0) => format!("{} running", counted(n as u64, "Task")),
        (0, n) => format!("{} Paused", counted(n as u64, "Task")),
        (w, n) => format!("{} running, {} Paused", counted(w as u64, "Task"), count(n as u64)),
    }
}

/// "3 items", "1 Cleanable": what a Proposal's rows are.
pub fn rows_counted(change: Change, n: usize) -> String {
    match change {
        Change::Trash => counted(n as u64, "item"),
        Change::Clean => counted(n as u64, "Cleanable"),
    }
}

/// What a Proposal asks, in a line: "Move 3 items (1.2 GB) to the Trash".
pub fn asks(p: &Proposal) -> String {
    let what = rows_counted(p.change, p.rows.len());
    let total = size(p.on_disk_size());
    match p.change {
        Change::Trash => format!("Move {what} ({total}) to the Trash"),
        Change::Clean => format!("Clean {what} ({total}), removed permanently"),
    }
}

/// Where an answered Proposal stands, in a line: "Applied: moved 2 items to the Trash".
pub fn answered(p: &Proposal) -> String {
    match (p.status, &p.outcome) {
        (Status::Pending, _) => "Pending".to_owned(),
        (Status::Dismissed, _) => "Dismissed: nothing moved".to_owned(),
        (Status::Lapsed, _) => "Lapsed unanswered: nothing moved".to_owned(),
        (Status::Applied, None) => "Applied".to_owned(),
        (Status::Applied, Some(o)) if !o.cleaned.is_empty() => {
            format!("Applied: cleaned {}", counted(o.cleaned.len() as u64, "Cleanable"))
        }
        (Status::Applied, Some(o)) if !o.trashed.is_empty() => {
            format!("Applied: moved {} to the Trash", counted(o.trashed.len() as u64, "item"))
        }
        (Status::Applied, Some(_)) => "Applied: nothing moved".to_owned(),
    }
}

/// A Proposal open on the page: which of its rows are ticked.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub proposal: Proposal,
    /// `ticked[i]` for `proposal.rows[i]`; every row starts ticked.
    pub ticked: Vec<bool>,
}

impl Review {
    pub fn new(proposal: Proposal) -> Review {
        let ticked = vec![true; proposal.rows.len()];
        Review { proposal, ticked }
    }

    /// The ticked rows: count and On-disk Size.
    pub fn ticked_total(&self) -> (usize, u64) {
        self.proposal
            .rows
            .iter()
            .zip(&self.ticked)
            .filter(|(_, t)| **t)
            .fold((0, 0), |(n, b), (r, _)| (n + 1, b + r.on_disk_size))
    }

    /// Ticks the rows `ids` when any of them is unticked, else unticks them all.
    pub fn toggle(&mut self, ids: &[u32]) {
        let tick = ids.iter().any(|&i| !self.ticked.get(i as usize).copied().unwrap_or(true));
        for &i in ids {
            if let Some(t) = self.ticked.get_mut(i as usize) {
                *t = tick;
            }
        }
    }

    /// Whether a press on the rows `ids` would tick them (rather than untick).
    pub fn would_tick(&self, ids: &[u32]) -> bool {
        ids.iter().any(|&i| !self.ticked.get(i as usize).copied().unwrap_or(true))
    }
}

/// The confirmation before Apply: what the Proposal, checked against the Index again just now,
/// changes among the ticked rows, and what it leaves out. As `ve proposals --apply` asks.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    pub check: Check,
    /// The paths that go: still as proposed, and ticked.
    pub paths: Vec<std::path::PathBuf>,
    pub bytes: u64,
}

impl Confirm {
    pub fn new(check: Check, review: &Review) -> Confirm {
        let ticked: std::collections::HashSet<&std::path::Path> = review
            .proposal
            .rows
            .iter()
            .zip(&review.ticked)
            .filter(|(_, t)| **t)
            .map(|(r, _)| r.path.as_path())
            .collect();
        let go: Vec<_> = check.keep.iter().filter(|r| ticked.contains(r.path.as_path())).collect();
        let bytes = go.iter().map(|r| r.on_disk_size).sum();
        let paths = go.into_iter().map(|r| r.path.clone()).collect();
        Confirm { check, paths, bytes }
    }

    /// The dialog's title, its button, and its words.
    pub fn words(&self) -> (String, &'static str, String) {
        let p = &self.check.proposal;
        let n = rows_counted(p.change, self.paths.len());
        let mut words = match (p.change, self.paths.is_empty()) {
            (Change::Trash, true) => "Nothing is left to move to the Trash.".to_owned(),
            (Change::Clean, true) => "Nothing is left to Clean.".to_owned(),
            (Change::Trash, false) => format!(
                "This moves {n}, {} on disk, to the Trash. They can be restored from the Trash, and keep using space until the Trash is emptied.",
                size(self.bytes)
            ),
            (Change::Clean, false) => format!(
                "This cleans {n}, about {}: they are removed permanently, bypassing the Trash, and cannot be restored.",
                size(self.bytes)
            ),
        };
        if !self.check.dropped.is_empty() {
            words.push_str(&format!(
                " Left out, {}: {}.",
                rows_counted(p.change, self.check.dropped.len()),
                self.check
                    .dropped
                    .iter()
                    .map(|d| format!("{} ({})", d.path.display(), d.why.text()))
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
        let (title, ok) = match p.change {
            Change::Trash => (format!("Move {n} to the Trash?"), "Move to Trash"),
            Change::Clean => (format!("Clean {n}?"), "Clean"),
        };
        (title, ok, words)
    }
}

/// What the page says once Apply is done: "Proposal 3 is applied: moved 2 items to the Trash."
pub fn applied_note(p: &Proposal) -> String {
    let mut note = format!("Proposal {} is applied", p.id);
    let o = p.outcome.clone().unwrap_or_default();
    let mut said = Vec::new();
    if !o.trashed.is_empty() {
        said.push(format!("moved {} to the Trash", counted(o.trashed.len() as u64, "item")));
    }
    if !o.cleaned.is_empty() {
        said.push(format!("cleaned {}", counted(o.cleaned.len() as u64, "Cleanable")));
    }
    if said.is_empty() {
        said.push("nothing moved".to_owned());
    }
    note.push_str(": ");
    note.push_str(&said.join(", "));
    note.push('.');
    // As `ve proposals --apply` reports them: each row left out or not changed, and why.
    let failed = if p.change == Change::Clean {
        "Could not clean"
    } else {
        "Could not move"
    };
    for d in &o.dropped {
        note.push_str(&format!(" Left out {}: {}.", d.path.display(), d.why.text()));
    }
    for f in &o.failed {
        note.push_str(&format!(" {failed} {}: {}.", f.path.display(), f.error));
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use ve_engine::proposals::{Dropped, Row, Why};

    fn row(path: &str, bytes: u64) -> Row {
        Row {
            path: PathBuf::from(path),
            is_dir: false,
            on_disk_size: bytes,
            modified: 0,
            rule: None,
            command: None,
        }
    }

    fn proposal(rows: Vec<Row>) -> Proposal {
        Proposal {
            id: 7,
            agent: "test-agent".into(),
            change: Change::Trash,
            reason: "old downloads".into(),
            submitted_at: 0,
            lapses_at: 86_400,
            status: Status::Pending,
            answered_at: None,
            rows,
            outcome: None,
        }
    }

    #[test]
    fn the_rail_counts_paused_tasks_apart_from_running_ones() {
        assert_eq!(rail_tasks(0, 0), "No Tasks running");
        assert_eq!(rail_tasks(2, 0), "2 Tasks running");
        assert_eq!(rail_tasks(1, 1), "1 Task Paused");
        assert_eq!(rail_tasks(3, 1), "2 Tasks running, 1 Paused");
    }

    #[test]
    fn a_toggle_unticks_ticked_rows_and_ticks_a_mixed_choice() {
        let mut r = Review::new(proposal(vec![row("/a", 1), row("/b", 2), row("/c", 4)]));
        assert_eq!(r.ticked_total(), (3, 7));
        r.toggle(&[1]);
        assert_eq!(r.ticked, [true, false, true]);
        assert_eq!(r.ticked_total(), (2, 5));
        assert!(r.would_tick(&[0, 1]));
        r.toggle(&[0, 1]);
        assert_eq!(r.ticked, [true, true, true]);
    }

    #[test]
    fn apply_takes_the_ticked_rows_still_as_proposed_and_says_what_it_leaves_out() {
        let p = proposal(vec![row("/a", 1), row("/b", 2), row("/c", 4)]);
        let mut review = Review::new(p.clone());
        review.toggle(&[0]);
        let check = Check {
            proposal: p,
            keep: vec![row("/a", 1), row("/b", 2)],
            dropped: vec![Dropped {
                path: PathBuf::from("/c"),
                why: Why::Vanished,
            }],
        };
        let confirm = Confirm::new(check, &review);
        assert_eq!(confirm.paths, [PathBuf::from("/b")]);
        let (title, ok, words) = confirm.words();
        assert_eq!(title, "Move 1 item to the Trash?");
        assert_eq!(ok, "Move to Trash");
        assert!(words.contains("/c (gone since it was proposed)"), "{words}");
    }

    #[test]
    fn a_task_counts_what_it_counts_and_nothing_else() {
        let t = TaskRow {
            id: 1,
            kind: "Sync",
            label: "Sync /home".into(),
            started_by: "Started by the app",
            elapsed: Duration::from_secs(61),
            done: 5,
            total: Some(10),
            unit: "Entries read",
            cancellable: true,
            cancelling: false,
            paused: true,
            outcome: None,
            retry: false,
            background: true,
        };
        assert_eq!(t.progress().as_deref(), Some("5 of 10 Entries read"));
        assert_eq!(t.fraction(), Some(0.5));
        assert_eq!(duration_text(t.elapsed), "1 min 1 s");
        let quiet = TaskRow {
            total: None,
            unit: "",
            ..t
        };
        assert_eq!(quiet.progress(), None);
    }

    #[test]
    fn an_answered_proposal_says_where_it_stands() {
        let mut p = proposal(vec![row("/a", 1)]);
        p.status = Status::Dismissed;
        assert_eq!(answered(&p), "Dismissed: nothing moved");
        p.status = Status::Applied;
        p.outcome = Some(ve_engine::proposals::Outcome {
            trashed: vec![PathBuf::from("/a")],
            ..Default::default()
        });
        assert_eq!(answered(&p), "Applied: moved 1 item to the Trash");
        assert_eq!(applied_note(&p), "Proposal 7 is applied: moved 1 item to the Trash.");
    }
}
