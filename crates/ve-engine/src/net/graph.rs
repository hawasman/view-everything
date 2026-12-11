//! What Network's graph draws (#132): the bytes received and sent over a stretch of the
//! Timeline, cut into equal slices, from the seconds of the last hour and, older than them, the
//! per-minute rollups on disk (ADR-0019); in all over every interface, or for one Program from
//! its Traffic.

use super::traffic::{Bytes, Flow, tables_read};
use super::{Net, Reading};
use crate::perf;
use parking_lot::Mutex;
use std::sync::Arc;

/// The rollups last read for a graph, `first` to `last` (by minute start): a page asks for
/// the same stretch every few seconds as it slides forward, and 30 days of rollups take a
/// while to read, so a stretch that only moved on reads only its new minutes.
struct Cached {
    first: i64,
    last: i64,
    minutes: Arc<Vec<perf::Minute>>,
}

#[derive(Default)]
pub(crate) struct GraphCache(Mutex<Option<Cached>>);

/// Adds the bytes to slice `at`, which becomes known with them.
fn add(slices: &mut [Option<Bytes>], at: usize, received: u64, sent: u64) {
    if let Some(slot) = slices.get_mut(at) {
        let b = slot.get_or_insert_with(Bytes::default);
        b.received += received;
        b.sent += sent;
    }
}

/// Adds a minute's bytes starting at second `time` to the slices it covers, evenly, so a
/// graph finer than a minute shows no comb of single-slice bars.
fn add_minute(slices: &mut [Option<Bytes>], time: i64, from: i64, span: i64, received: u64, sent: u64) {
    let last = slices.len().saturating_sub(1);
    let (a, b) = (
        slice_of(time, from, span, slices.len()),
        slice_of(time + 59, from, span, slices.len()).min(last),
    );
    let n = (b.saturating_sub(a) + 1) as u64;
    for (i, at) in (a..=b.max(a)).enumerate() {
        // The last slice takes what does not divide evenly.
        let last = i as u64 + 1 == n;
        let (r, s) = (received / n, sent / n);
        let (r, s) = if last { (r + received % n, s + sent % n) } else { (r, s) };
        add(slices, at, r, s);
    }
}

/// What `program` moved in `flows`.
fn moved_by(flows: &[Flow], program: &str) -> Option<(u64, u64)> {
    flows
        .iter()
        .filter(|f| &*f.program == program)
        .map(|f| (f.received, f.sent))
        .reduce(|a, b| (a.0 + b.0, a.1 + b.1))
}

impl Net {
    /// `from` to `to` (inclusive) cut into `slices` equal slices, each with the bytes every
    /// interface received and sent in it, or `None` where nothing was recorded: a gap. The
    /// seconds still on the Timeline count each second; older whole minutes count their rollup.
    pub fn graph(&self, from: i64, to: i64, slices: usize) -> Vec<Option<Bytes>> {
        let mut out = vec![None; slices];
        if slices == 0 || to < from {
            return out;
        }
        let span = to - from + 1;
        for m in self.older_minutes(from, to).iter() {
            if m.received.is_some() || m.sent.is_some() {
                add_minute(&mut out, m.time, from, span, m.received.unwrap_or(0), m.sent.unwrap_or(0));
            }
        }
        self.store.timeline(|timeline| {
            for (time, sample) in timeline.range(from, to) {
                let Reading::Value(interfaces) = &sample.network else { continue };
                let known = |r: &Reading<u64>| r.value().copied();
                let received = interfaces.iter().filter_map(|i| known(&i.received)).reduce(|a, b| a + b);
                let sent = interfaces.iter().filter_map(|i| known(&i.sent)).reduce(|a, b| a + b);
                if received.is_some() || sent.is_some() {
                    add(
                        &mut out,
                        slice_of(time, from, span, slices),
                        received.unwrap_or(0),
                        sent.unwrap_or(0),
                    );
                }
            }
        });
        out
    }

    /// [`Net::graph`] for one Program (its executable's path, as [`Flow::program`] names it):
    /// what it moved with every Destination, from its Traffic. A slice where Traffic was read
    /// and the Program moved nothing is zero; one where none was read is a gap.
    pub fn program_graph(&self, program: &str, from: i64, to: i64, slices: usize) -> Vec<Option<Bytes>> {
        let mut out = vec![None; slices];
        if slices == 0 || to < from {
            return out;
        }
        let span = to - from + 1;
        for m in self.older_minutes(from, to).iter() {
            if let Some(flows) = &m.flows {
                let (received, sent) = moved_by(flows, program).unwrap_or_default();
                add_minute(&mut out, m.time, from, span, received, sent);
            }
        }
        let tables = self.store.timeline(|t| tables_read(t, from, to));
        for table in tables {
            let (received, sent) = moved_by(&table.flows, program).unwrap_or_default();
            add(&mut out, slice_of(table.time, from, span, slices), received, sent);
        }
        out
    }

    /// The rollups of the minutes from `from` to `to` that are wholly older than the Timeline's
    /// first second (the seconds count the rest). A stretch that only slid forward since the
    /// last call reads only its new minutes.
    fn older_minutes(&self, from: i64, to: i64) -> Arc<Vec<perf::Minute>> {
        let oldest = self.store.timeline(|t| t.range(i64::MIN, i64::MAX).next().map(|(t, _)| t));
        let first = (from + 59).div_euclid(60) * 60;
        let last = match oldest {
            Some(o) => (o.div_euclid(60) * 60 - 60).min(to),
            None => to,
        };
        if first > last {
            return Arc::default();
        }
        let mut cache = self.graph.0.lock();
        match cache.as_mut() {
            Some(c) if (c.first, c.last) == (first, last) => {}
            Some(c) if c.first <= first && c.last <= last && first <= c.last + 60 => {
                let minutes = Arc::make_mut(&mut c.minutes);
                minutes.retain(|m| m.time >= first);
                if last > c.last {
                    minutes.extend(self.store.minutes(c.last + 60, last));
                }
                (c.first, c.last) = (first, last);
            }
            _ => {
                *cache = Some(Cached {
                    first,
                    last,
                    minutes: Arc::new(self.store.minutes(first, last)),
                });
            }
        }
        cache.as_ref().map_or_else(Arc::default, |c| c.minutes.clone())
    }
}

/// The slice second `time` falls in, of `slices` over the `span` seconds from `from`.
fn slice_of(time: i64, from: i64, span: i64, slices: usize) -> usize {
    (((time - from).max(0) as i128 * slices as i128) / span.max(1) as i128) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_falls_in_its_slice() {
        assert_eq!(slice_of(0, 0, 3600, 360), 0);
        assert_eq!(slice_of(9, 0, 3600, 360), 0);
        assert_eq!(slice_of(10, 0, 3600, 360), 1);
        assert_eq!(slice_of(3599, 0, 3600, 360), 359);
    }

    #[test]
    fn a_minute_spreads_over_the_slices_it_covers() {
        // Ten-second slices: a minute covers six of them.
        let mut out = vec![None; 360];
        add_minute(&mut out, 60, 0, 3600, 605, 60);
        let filled: Vec<usize> = (0..360).filter(|&i| out[i].is_some()).collect();
        assert_eq!(filled, [6, 7, 8, 9, 10, 11]);
        assert_eq!(out[6], Some(Bytes { received: 100, sent: 10 }));
        let total: u64 = out.iter().flatten().map(|b| b.received).sum();
        assert_eq!(total, 605, "what does not divide evenly is kept");
        // Hour slices: a minute is in one.
        let mut out = vec![None; 24];
        add_minute(&mut out, 7_200, 0, 86_400, 600, 60);
        assert_eq!(out[2], Some(Bytes { received: 600, sent: 60 }));
    }

    #[test]
    fn a_programs_bytes_are_its_flows_only() {
        let flow = |program: &str, received, sent| Flow {
            program: program.into(),
            destination: "10.0.0.1".parse().unwrap(),
            received,
            sent,
        };
        let flows = [
            flow("/usr/bin/steam", 5, 1),
            flow("/usr/bin/curl", 7, 7),
            flow("/usr/bin/steam", 2, 0),
        ];
        assert_eq!(moved_by(&flows, "/usr/bin/steam"), Some((7, 1)));
        assert_eq!(moved_by(&flows, "/usr/bin/rsync"), None);
    }
}
