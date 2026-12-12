//! Marks on the Network's Timeline (#131) through the `Net` handle, read from fixture
//! per-minute rollups on disk: spikes with the Program and Destination behind them, and new
//! Programs and Destinations.

use flate2::{Compression, write::GzEncoder};
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use ve_engine::net::{Bytes, Flow, Net, New, Socket};
use ve_engine::perf::{Backend, Counters, Minute, Perf, ProcessCountersTable, Reading};

const MB: u64 = 1024 * 1024;

struct Idle;

impl Backend for Idle {
    fn read(&mut self) -> Counters {
        Counters {
            cpu: Reading::Unsupported,
            core_kinds: Arc::from([]),
            memory: Reading::Unsupported,
            disks: Reading::Unsupported,
            network: Reading::Unsupported,
        }
    }

    fn processes(&mut self, _: bool) -> Reading<ProcessCountersTable> {
        Reading::Unsupported
    }

    fn connections(&mut self) -> Reading<Vec<Socket>> {
        Reading::Unsupported
    }
}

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

/// `minutes` written to Timeline folder `dir` as one day's log of rollups.
fn write(dir: &Path, minutes: &[Minute]) {
    let mut member = GzEncoder::new(Vec::new(), Compression::default());
    for m in minutes {
        member.write_all(&serde_json::to_vec(m).unwrap()).unwrap();
        member.write_all(b"\n").unwrap();
    }
    let start = minutes[0].time;
    fs::write(dir.join(format!("minutes-{start}.jsonl.gz")), member.finish().unwrap()).unwrap();
}

fn net_over(dir: &Path) -> (Perf, Net) {
    let perf = Perf::manual(Box::new(Idle), Arc::new(|| {}));
    perf.open_disk(dir.to_path_buf(), u64::MAX);
    let net = Net::new(&perf);
    (perf, net)
}

/// A day: firefox browsing 1 MB a minute from 10.0.0.1, then from minute 600 a seven-minute
/// download where Steam takes 900 MB a minute from 203.0.113.5 and some from 203.0.113.6, and
/// firefox its usual MB.
fn day() -> Vec<Minute> {
    (0..720)
        .map(|i| {
            let t = 86_400 + 60 * i;
            if (600..607).contains(&i) {
                minute(
                    t,
                    &[
                        ("/opt/steam/steam", "203.0.113.5", 900 * MB, MB),
                        ("/opt/steam/steam", "203.0.113.6", 20 * MB, 0),
                        ("/usr/bin/firefox", "10.0.0.1", MB, 0),
                    ],
                )
            } else {
                minute(t, &[("/usr/bin/firefox", "10.0.0.1", MB, 0)])
            }
        })
        .collect()
}

#[test]
fn the_latest_spike_names_its_program_and_top_destination() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &day());
    let (_perf, net) = net_over(dir.path());
    let now = 86_400 + 720 * 60;

    let spike = net.latest_spike(now).expect("the download is a spike");
    let start = 86_400 + 600 * 60;
    assert_eq!(
        (spike.from, spike.to),
        (start, start + 7 * 60 - 1),
        "seven marked minutes are one spike"
    );
    assert_eq!(spike.moved.received, 7 * 921 * MB);
    let top = spike.top.as_ref().unwrap();
    assert_eq!((&*top.program, top.received), ("/opt/steam/steam", 7 * 920 * MB));
    assert_eq!(spike.destination().unwrap().address.to_string(), "203.0.113.5");

    // Over a day later it is no longer the latest of the last 24 hours.
    assert_eq!(net.latest_spike(now + 86_400), None);
}

#[test]
fn a_quiet_machine_is_never_marked() {
    let dir = tempfile::tempdir().unwrap();
    // Idle for hours, then 9 MB in a minute: far above its usual, but under 10 MB.
    let mut minutes: Vec<Minute> = (0..600).map(|i| minute(86_400 + 60 * i, &[])).collect();
    minutes.push(minute(86_400 + 600 * 60, &[("/usr/bin/curl", "10.0.0.2", 9 * MB, 9 * MB)]));
    write(dir.path(), &minutes);
    let (_perf, net) = net_over(dir.path());
    assert_eq!(net.spikes(0, 86_400 * 2), vec![]);
}

#[test]
fn new_programs_and_destinations_are_marked_once() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &day());
    let (_perf, net) = net_over(dir.path());
    let now = 86_400 + 720 * 60;
    let start = 86_400 + 600 * 60;
    let new = |time, program: &str, destination: Option<&str>| New {
        time,
        program: program.into(),
        destination: destination.map(|d| d.parse().unwrap()),
    };
    assert_eq!(net.new_marks(86_400, 86_400), vec![new(86_400, "/usr/bin/firefox", None)]);
    assert_eq!(
        net.new_marks(86_400 + 60, now),
        vec![new(start, "/opt/steam/steam", None)],
        "Steam's Destinations come with it; firefox's is not new"
    );
}

#[test]
fn fixture_traffic_given_to_a_running_app_is_marked_after_its_own_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let now = 1_800_000_000;
    let (perf, net) = net_over(dir.path());
    // The app has recorded and folded a minute of its own, newer than the fixture's.
    write(dir.path(), &[minute(now - 120, &[("/usr/bin/firefox", "10.0.0.1", MB, 0)])]);
    assert_eq!(net.spikes(now - 86_400 + 1, now), vec![]);

    perf.import_minutes(&ve_engine::net::fixture::minutes(now)).unwrap();
    net.refold_marks();
    let spikes = net.spikes(now - 86_400 + 1, now);
    assert_eq!(spikes.len(), 1, "{spikes:?}");
    assert_eq!(&*spikes[0].top.as_ref().unwrap().program, ve_engine::net::fixture::STORE);
    let new = net.new_marks(now - 86_400 + 1, now);
    assert!(
        new.iter()
            .any(|n| &*n.program == ve_engine::net::fixture::BACKUP && n.destination.is_none())
    );
}
