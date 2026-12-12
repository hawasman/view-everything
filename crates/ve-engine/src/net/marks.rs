//! Marks on the Network's Timeline (#131), read from the per-minute rollups (ADR-0019):
//!
//! - a **spike**: a minute whose Traffic received or sent is above the [`SPIKE_PERCENTILE`]
//!   of the minutes of the [`SPIKE_BASELINE`] before it *and* at least [`SPIKE_AT_LEAST`]; a run of
//!   marked minutes is one spike;
//! - a **new Program**: a Program's first Traffic ever recorded;
//! - a **new Destination**: a Destination a Program never reached before.
//!
//! "Ever" is the rollups on disk: the last 30 days, each minute keeping its top Program and
//! Destination pairs. No mark raises a notification; alerts come with blocking.

use super::traffic::{Bytes, Flow};
use crate::perf::Minute;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;

/// The share of the baseline's minutes a spike's minute moves more than.
pub const SPIKE_PERCENTILE: f64 = 0.99;

/// The fewest bytes received or sent in a minute that make a spike: a quiet machine is never
/// marked.
pub const SPIKE_AT_LEAST: u64 = 10 * 1024 * 1024;

/// How far back the minutes a spike is measured against reach: 7 days.
///
/// With less history (a new install, a Timeline under 7 days) the baseline is every minute
/// there is: no minimum history is waited for. The percentile is by nearest rank, so with
/// under 100 minutes it is the busiest of them, and a minute must move more than every earlier
/// one (and [`SPIKE_AT_LEAST`]). Only the very first minute recorded, with nothing before it to
/// stand out from, is never a spike. A spike well above everything else is marked from the
/// second minute on, and a machine that is always busy is not marked while its history fills.
pub const SPIKE_BASELINE: i64 = 7 * 86_400;

/// A run of consecutive spike minutes: from the first minute's start to the last's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpikeRun {
    /// The first minute's start (Unix seconds).
    pub from: i64,
    /// The last minute's last second.
    pub to: i64,
    /// What it moved in all.
    pub moved: Bytes,
}

/// A Program's first Traffic, or the first time a Program reached a Destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct New {
    /// The minute's start.
    pub time: i64,
    pub program: Arc<str>,
    /// `None` for a new Program; the Destination for a new Destination of a Program seen before.
    pub destination: Option<IpAddr>,
}

/// What the marks are read from, folded minute by minute, oldest first: each minute's Traffic
/// for the baseline, and the first minute each Program and each Program and Destination pair
/// was seen.
#[derive(Default)]
pub struct Marks {
    /// The minutes folded in the last [`SPIKE_BASELINE`], their Traffic and whether each was a
    /// spike against the minutes before it, oldest first.
    totals: VecDeque<(i64, Bytes, bool)>,
    /// The received and the sent of `totals`, each sorted, for the baseline's percentile.
    received: Vec<u64>,
    sent: Vec<u64>,
    first_program: HashMap<Arc<str>, i64>,
    first_pair: HashMap<(Arc<str>, IpAddr), i64>,
    /// The newest minute folded.
    through: Option<i64>,
}

impl Marks {
    /// The newest minute folded.
    pub fn through(&self) -> Option<i64> {
        self.through
    }

    /// Folds `minute`, newer than every minute folded so far (an older one is ignored). A
    /// minute without Traffic (not read, or a log from before Traffic was kept per Program)
    /// counts for nothing.
    pub fn fold(&mut self, minute: &Minute) {
        if self.through.is_some_and(|t| minute.time <= t) {
            return;
        }
        self.through = Some(minute.time);
        let Some(flows) = &minute.flows else { return };
        while let Some(&(t, b, _)) = self.totals.front() {
            if t > minute.time - SPIKE_BASELINE {
                break;
            }
            self.totals.pop_front();
            remove(&mut self.received, b.received);
            remove(&mut self.sent, b.sent);
        }
        let b = total(flows, minute.other);
        // With no minutes before it there is nothing to stand out from.
        let spike = !self.received.is_empty() && (b.received > threshold(&self.received) || b.sent > threshold(&self.sent));
        self.totals.push_back((minute.time, b, spike));
        insert(&mut self.received, b.received);
        insert(&mut self.sent, b.sent);
        for f in flows.iter().filter(|f| f.moved() > 0) {
            self.first_program.entry(f.program.clone()).or_insert(minute.time);
            self.first_pair.entry((f.program.clone(), f.destination)).or_insert(minute.time);
        }
    }

    /// The spikes whose minutes start from `from` to `to` (inclusive), oldest first: each run
    /// of consecutive minutes whose received or sent is above the [`SPIKE_PERCENTILE`] of the
    /// folded minutes of the [`SPIKE_BASELINE`] before it and at least [`SPIKE_AT_LEAST`]. A
    /// minute's mark is decided when it is folded, so later minutes never change it.
    pub fn spikes(&self, from: i64, to: i64) -> Vec<SpikeRun> {
        let mut runs: Vec<SpikeRun> = Vec::new();
        for &(time, b, _) in self.totals.iter().filter(|(t, _, spike)| *spike && (from..=to).contains(t)) {
            match runs.last_mut() {
                Some(run) if run.to + 1 == time => {
                    run.to = time + 59;
                    run.moved.received += b.received;
                    run.moved.sent += b.sent;
                }
                _ => runs.push(SpikeRun {
                    from: time,
                    to: time + 59,
                    moved: b,
                }),
            }
        }
        runs
    }

    /// The new Programs and new Destinations of the minutes from `from` to `to` (inclusive),
    /// oldest first. A new Program's Destinations are not marked again.
    pub fn new_marks(&self, from: i64, to: i64) -> Vec<New> {
        let within = |t: &i64| (from..=to).contains(t);
        let programs = self.first_program.iter().filter(|(_, t)| within(t)).map(|(p, &time)| New {
            time,
            program: p.clone(),
            destination: None,
        });
        let destinations = self
            .first_pair
            .iter()
            .filter(|((p, _), t)| within(t) && self.first_program.get(p) != Some(t))
            .map(|((p, d), &time)| New {
                time,
                program: p.clone(),
                destination: Some(*d),
            });
        let mut new: Vec<New> = programs.chain(destinations).collect();
        new.sort_by(|a, b| {
            (a.time, &a.program, a.destination.is_some(), a.destination).cmp(&(b.time, &b.program, b.destination.is_some(), b.destination))
        });
        new
    }
}

/// A minute's Traffic: its kept Flows and the rest.
fn total(flows: &[Flow], other: Bytes) -> Bytes {
    flows.iter().fold(other, |t, f| Bytes {
        received: t.received + f.received,
        sent: t.sent + f.sent,
    })
}

fn insert(sorted: &mut Vec<u64>, value: u64) {
    let at = sorted.partition_point(|&v| v < value);
    sorted.insert(at, value);
}

fn remove(sorted: &mut Vec<u64>, value: u64) {
    if let Ok(at) = sorted.binary_search(&value) {
        sorted.remove(at);
    }
}

/// What a minute must move more than to be a spike: the [`SPIKE_PERCENTILE`] of the `sorted`
/// minutes before it (nearest rank), and no less than just under [`SPIKE_AT_LEAST`] (see
/// [`SPIKE_BASELINE`] for little history).
fn threshold(sorted: &[u64]) -> u64 {
    let floor = SPIKE_AT_LEAST - 1;
    if sorted.is_empty() {
        return floor;
    }
    let rank = ((SPIKE_PERCENTILE * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1].max(floor)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    /// The rollup of the minute starting `time`: each (Program, Destination, received, sent).
    fn minute(time: i64, flows: &[(&str, &str, u64, u64)]) -> Minute {
        Minute {
            time,
            seconds: 60,
            cpu: None,
            cpu_peak: None,
            memory: None,
            disk_read: None,
            disk_write: None,
            received: None,
            sent: None,
            processes: Vec::new(),
            flows: Some(
                flows
                    .iter()
                    .map(|&(program, destination, received, sent)| Flow {
                        program: program.into(),
                        destination: destination.parse().unwrap(),
                        received,
                        sent,
                    })
                    .collect(),
            ),
            other: Bytes::default(),
        }
    }

    /// `n` minutes from `start` where firefox receives `received` bytes from 10.0.0.1.
    fn steady(start: i64, n: i64, received: u64) -> Vec<Minute> {
        (0..n)
            .map(|i| minute(start + 60 * i, &[("firefox", "10.0.0.1", received, 0)]))
            .collect()
    }

    fn folded(minutes: &[Minute]) -> Marks {
        let mut marks = Marks::default();
        for m in minutes {
            marks.fold(m);
        }
        marks
    }

    #[test]
    fn a_run_of_minutes_above_the_weeks_p99_and_10_mb_is_one_spike() {
        let mut minutes = steady(0, 300, MB);
        // Three minutes of a download, a quiet one, then an upload of one minute.
        let t = 300 * 60;
        minutes.push(minute(t, &[("steam", "10.0.0.7", 900 * MB, MB)]));
        minutes.push(minute(t + 60, &[("steam", "10.0.0.7", 800 * MB, 0)]));
        minutes.push(minute(t + 120, &[("steam", "10.0.0.7", 700 * MB, 0)]));
        minutes.push(minute(t + 180, &[("firefox", "10.0.0.1", MB, 0)]));
        minutes.push(minute(t + 240, &[("rsync", "10.0.0.8", 0, 40 * MB)]));
        let marks = folded(&minutes);
        assert_eq!(
            marks.spikes(0, t + 240),
            vec![
                SpikeRun {
                    from: t,
                    to: t + 179,
                    moved: Bytes {
                        received: 2_400 * MB,
                        sent: MB
                    }
                },
                SpikeRun {
                    from: t + 240,
                    to: t + 299,
                    moved: Bytes {
                        received: 0,
                        sent: 40 * MB
                    }
                },
            ]
        );
        assert_eq!(marks.spikes(t + 60, t + 200).len(), 1, "only the spikes starting in the Span");
    }

    #[test]
    fn a_quiet_machine_under_10_mb_a_minute_is_never_marked() {
        // Nearly always idle, so 9 MB is far above the p99, but under 10 MB.
        let mut minutes = steady(0, 500, 0);
        minutes.push(minute(500 * 60, &[("curl", "10.0.0.2", 9 * MB, 9 * MB)]));
        assert_eq!(folded(&minutes).spikes(0, i64::MAX), vec![]);
    }

    #[test]
    fn with_little_history_a_spike_is_measured_against_what_there_is() {
        // Two minutes of history: a download after a quiet minute is a spike.
        let first = [
            minute(0, &[("firefox", "10.0.0.1", MB, 0)]),
            minute(60, &[("steam", "10.0.0.7", 3_000 * MB, 0)]),
        ];
        assert_eq!(folded(&first).spikes(0, i64::MAX).len(), 1);
        // An hour of history: above its busiest minute is a spike, at it is not.
        let mut minutes = steady(0, 59, 20 * MB);
        minutes.push(minute(59 * 60, &[("firefox", "10.0.0.1", 30 * MB, 0)]));
        minutes.push(minute(60 * 60, &[("firefox", "10.0.0.1", 30 * MB, 0)]));
        minutes.push(minute(61 * 60, &[("steam", "10.0.0.7", 3_000 * MB, 0)]));
        let marks = folded(&minutes);
        let starts: Vec<i64> = marks.spikes(0, i64::MAX).iter().map(|s| s.from).collect();
        assert_eq!(starts, [59 * 60, 61 * 60], "the first above 20 MB, and the download");
    }

    #[test]
    fn a_minute_no_busier_than_the_weeks_p99_is_no_spike() {
        // A busy machine: 50 MB every minute, and a minute of 50 MB is just a minute.
        let minutes = steady(0, 500, 50 * MB);
        assert_eq!(folded(&minutes).spikes(0, i64::MAX), vec![]);
        // Minutes older than the week no longer raise the bar.
        let mut minutes = steady(0, 500, 500 * MB);
        let week_later = SPIKE_BASELINE + 500 * 60;
        minutes.extend(steady(week_later, 300, MB));
        minutes.push(minute(week_later + 300 * 60, &[("steam", "10.0.0.7", 100 * MB, 0)]));
        assert_eq!(folded(&minutes).spikes(week_later, i64::MAX).len(), 1);
    }

    #[test]
    fn a_spike_is_measured_against_the_minutes_before_it_only() {
        let mut minutes = steady(0, 300, MB);
        let t = 300 * 60;
        minutes.push(minute(t, &[("steam", "10.0.0.7", 100 * MB, 0)]));
        // A busier day after it does not take the mark back.
        minutes.extend(steady(t + 60, 300, 500 * MB));
        let marks = folded(&minutes);
        assert_eq!(marks.spikes(t, t).len(), 1);
    }

    #[test]
    fn a_programs_first_traffic_and_its_first_visit_to_a_destination_are_marked() {
        let minutes = vec![
            minute(0, &[("firefox", "10.0.0.1", 10, 0)]),
            minute(
                60,
                &[
                    ("firefox", "10.0.0.1", 10, 0),
                    ("steam", "10.0.0.7", 10, 0),
                    ("steam", "10.0.0.8", 10, 0),
                ],
            ),
            minute(
                120,
                &[
                    ("firefox", "10.0.0.1", 10, 0),
                    ("firefox", "10.0.0.2", 0, 5),
                    ("idle", "10.0.0.3", 0, 0),
                ],
            ),
        ];
        let marks = folded(&minutes);
        let new = |time, program: &str, destination: Option<&str>| New {
            time,
            program: program.into(),
            destination: destination.map(|d| d.parse().unwrap()),
        };
        assert_eq!(
            marks.new_marks(60, 120),
            vec![new(60, "steam", None), new(120, "firefox", Some("10.0.0.2")),],
            "steam's two Destinations come with steam; firefox's first is before the Span; nothing moved is no Traffic"
        );
        assert_eq!(marks.new_marks(0, 0), vec![new(0, "firefox", None)]);
    }
}
