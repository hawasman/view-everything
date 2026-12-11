//! Fixture Traffic for the UI sandbox and tests (#132): a day of per-minute rollups (ADR-0019)
//! written into a Timeline folder, with a spike, a new Program and a new Destination in it, so
//! Network has marks to show on a machine that recorded none. `ve ui fixture-traffic` writes it;
//! nothing in the app does.

use super::traffic::{Bytes, Flow};
use crate::perf::Minute;
use flate2::Compression;
use flate2::write::GzEncoder;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MB: u64 = 1024 * 1024;
const DAY: i64 = 86_400;

/// The Programs of the fixture, by executable path.
pub const BROWSER: &str = "/usr/lib/firefox/firefox";
pub const STORE: &str = "/usr/bin/steam";
pub const BACKUP: &str = "/usr/bin/rsync";

/// Where the fixture's marks fall, as seconds before the minute it is written up to.
pub const SPIKE_AGO: i64 = 3 * 3600;
/// Minutes the spike lasts.
pub const SPIKE_MINUTES: i64 = 3;
pub const NEW_PROGRAM_AGO: i64 = 90 * 60;
pub const NEW_DESTINATION_AGO: i64 = 50 * 60;

/// The fixture's minutes, ending ten minutes before `now` (so the app's own recording of the
/// last minutes stays its own) and starting 26 hours before that, oldest first: the browser
/// receiving about a megabyte a minute from one Destination, a three-minute download by the
/// store [`SPIKE_AGO`], the backup's first upload [`NEW_PROGRAM_AGO`] and the browser reaching
/// a new Destination [`NEW_DESTINATION_AGO`].
pub fn minutes(now: i64) -> Vec<Minute> {
    let end = now.div_euclid(60) * 60 - 600;
    let start = end - 26 * 3600;
    let spike = end - SPIKE_AGO;
    let flow = |program: &str, destination: &str, received: u64, sent: u64| Flow {
        program: program.into(),
        destination: destination.parse().expect("a fixture address"),
        received,
        sent,
    };
    (start..=end)
        .step_by(60)
        .map(|time| {
            // A little wobble, so the graph is not a flat line.
            let wobble = ((time / 60) % 7) as u64 * 90 * 1024;
            let mut flows = vec![flow(BROWSER, "1.1.1.1", 600 * 1024 + wobble, 60 * 1024)];
            if (spike..spike + 60 * SPIKE_MINUTES).contains(&time) {
                flows.push(flow(STORE, "8.8.8.8", 900 * MB, 2 * MB));
                flows.push(flow(STORE, "1.0.0.1", 120 * MB, MB));
            }
            if time == end - NEW_PROGRAM_AGO {
                flows.push(flow(BACKUP, "9.9.9.9", 64 * 1024, 5 * MB));
            }
            if time == end - NEW_DESTINATION_AGO {
                flows.push(flow(BROWSER, "8.8.4.4", 2 * MB, 128 * 1024));
            }
            flows.sort_by(super::traffic::most_first);
            let other = Bytes {
                received: 40 * 1024,
                sent: 8 * 1024,
            };
            let (received, sent) = flows
                .iter()
                .fold((other.received, other.sent), |(r, s), f| (r + f.received, s + f.sent));
            Minute {
                time,
                seconds: 60,
                cpu: None,
                cpu_peak: None,
                memory: None,
                disk_read: None,
                disk_write: None,
                received: Some(received),
                sent: Some(sent),
                processes: Vec::new(),
                flows: Some(flows),
                other,
            }
        })
        .collect()
}

/// Writes [`minutes`] into Timeline folder `dir` (made if missing), one log per day as the
/// recorder writes them, and returns the logs written.
pub fn write(dir: &Path, now: i64) -> io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let mut days: BTreeMap<i64, Vec<Minute>> = BTreeMap::new();
    for m in minutes(now) {
        days.entry(m.time.div_euclid(DAY) * DAY).or_default().push(m);
    }
    let mut written = Vec::new();
    for minutes in days.into_values() {
        let path = dir.join(format!("minutes-{}.jsonl.gz", minutes[0].time));
        let mut log = GzEncoder::new(Vec::new(), Compression::default());
        for m in &minutes {
            let mut line = serde_json::to_vec(m).map_err(io::Error::other)?;
            line.push(b'\n');
            log.write_all(&line)?;
        }
        std::fs::write(&path, log.finish()?)?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::marks::Marks;

    #[test]
    fn the_fixture_has_one_spike_a_new_program_and_a_new_destination() {
        let now = 1_765_402_400;
        let minutes = minutes(now);
        let mut marks = Marks::default();
        for m in &minutes {
            marks.fold(m);
        }
        let end = minutes.last().unwrap().time;
        let spikes = marks.spikes(i64::MIN, i64::MAX);
        assert_eq!(spikes.len(), 1, "{spikes:?}");
        assert_eq!(
            (spikes[0].from, spikes[0].to),
            (end - SPIKE_AGO, end - SPIKE_AGO + 60 * SPIKE_MINUTES - 1)
        );
        let new = marks.new_marks(end - 2 * 3600, end);
        let new: Vec<(i64, &str, bool)> = new.iter().map(|n| (end - n.time, &*n.program, n.destination.is_some())).collect();
        assert_eq!(new, [(NEW_PROGRAM_AGO, BACKUP, false), (NEW_DESTINATION_AGO, BROWSER, true)]);
    }

    #[test]
    fn written_logs_read_back_as_the_recorder_reads_them() {
        let dir = tempfile::tempdir().unwrap();
        let now = 1_765_402_400;
        let logs = write(dir.path(), now).unwrap();
        assert!(logs.len() >= 2, "a day and a bit spans two logs");
        let perf = crate::perf::Perf::start(None, std::sync::Arc::new(|| {}));
        perf.open_disk(dir.path().to_path_buf(), crate::perf::CAP);
        assert_eq!(perf.minutes(i64::MIN, i64::MAX), minutes(now));
        // Network reads its marks, Traffic and graph from them.
        let net = crate::net::Net::new(&perf);
        let end = now.div_euclid(60) * 60 - 600;
        let spike = &net.spikes(end - DAY, end)[0];
        let top = spike.top.as_ref().unwrap();
        assert_eq!((&*top.program, top.destinations.len()), (STORE, 2));
        let span = net.traffic(spike.from, spike.to).unwrap();
        assert_eq!(span.programs[0].program, top.program);
        assert_eq!(span.programs[0].received, 3 * 1020 * MB);
        let graph = net.graph(end - DAY + 1, end + 59, 24);
        assert!(graph.iter().all(Option::is_some), "a day of rollups fills every hour");
        let busiest = graph.iter().flatten().map(Bytes::moved).max().unwrap();
        assert!(busiest > 1000 * MB, "the spike stands out of about 60 MB an hour");
        let program = net.program_graph(BACKUP, end - DAY + 1, end + 59, 24);
        assert_eq!(program.iter().flatten().map(|b| b.sent).sum::<u64>(), 5 * MB);
        // A graph that slid on by an hour reads what a fresh one does.
        let slid = net.graph(end - DAY + 3_601, end + 3_659, 24);
        assert_eq!(slid, crate::net::Net::new(&perf).graph(end - DAY + 3_601, end + 3_659, 24));
    }
}
