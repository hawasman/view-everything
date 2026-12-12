//! The Timeline on disk (ADR-0019) through the engine's handles: it survives a restart with
//! the closed stretch read as a gap, keeps per-minute rollups for 30 days and fits its cap by
//! dropping the oldest first.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use ve_core::CategoryMap;
use ve_engine::perf::{
    Backend, Counters, CpuCounters, CpuTimes, MINUTES_SPAN, Perf, ProcessCounters, ProcessCountersTable, ProcessId, Reading,
};
use ve_engine::timeline::Moment;
use ve_engine::{Config, Engine};

/// One CPU 30% busy, and one process taking all of it.
struct Steady {
    readings: u64,
}

impl Backend for Steady {
    fn read(&mut self) -> Counters {
        self.readings += 1;
        let times = CpuTimes {
            busy: 30 * self.readings,
            total: 100 * self.readings,
        };
        Counters {
            cpu: Reading::Value(CpuCounters {
                total: times,
                cores: vec![(0, times)],
            }),
            core_kinds: Arc::from([]),
            memory: Reading::Unsupported,
            disks: Reading::Unsupported,
            network: Reading::Unsupported,
        }
    }

    fn processes(&mut self, _: bool) -> Reading<ProcessCountersTable> {
        Reading::Value(ProcessCountersTable {
            processes: vec![ProcessCounters {
                id: ProcessId { pid: 7, start: 1 },
                ppid: 1,
                name: "builder".into(),
                cpu_ticks: 30 * self.readings,
                rss: Some(4096),
                io: None,
            }],
            boot_time: None,
            ticks_per_second: 100,
        })
    }
}

fn engine(data: &Path) -> Engine {
    let config = Config {
        index_path: Some(data.join("index.bin")),
        mounted: Vec::new(),
        volumes: Vec::new(),
        remotes: Vec::new(),
        intervals: Default::default(),
        categories: CategoryMap::builtin(),
        live_helper: false,
    };
    Engine::start_with_perf(config, Arc::new(|| {}), Box::new(Steady { readings: 0 }))
}

fn perf_in(dir: &Path, cap: u64) -> Perf {
    let perf = Perf::manual(Box::new(Steady { readings: 0 }), Arc::new(|| {}));
    perf.open_disk(dir.to_path_buf(), cap);
    perf
}

fn busy(perf: &Perf, time: i64) -> Option<f32> {
    perf.at(Moment::At(time))?.cpu.value()?.busy.value().copied()
}

#[test]
fn the_timeline_survives_a_restart_and_the_closed_stretch_is_a_gap() {
    let data = tempfile::tempdir().unwrap();
    let (before, processes) = {
        let engine = engine(data.path());
        for t in 1000..=1020 {
            engine.perf.tick(t);
        }
        let before: Vec<_> = (1001..=1020).map(|t| engine.perf.at(Moment::At(t))).collect();
        let processes = engine.perf.processes(Moment::At(1010));
        engine.shutdown();
        (before, processes)
    };
    assert!(before.iter().all(Option::is_some));
    assert!(processes.is_some());

    let engine = engine(data.path());
    // The Timeline loads beside the launch.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while engine.perf.count(1001, 1020) < 20 {
        assert!(std::time::Instant::now() < deadline, "the Timeline did not load");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // What was recorded before reads back as it was, the process tables included.
    let after: Vec<_> = (1001..=1020).map(|t| engine.perf.at(Moment::At(t))).collect();
    assert_eq!(after, before);
    assert_eq!(engine.perf.processes(Moment::At(1010)), processes);
    assert_eq!(engine.perf.count(1001, 1020), 20);

    // Recording again after the app was closed: the stretch between is a gap.
    for t in 1500..=1505 {
        engine.perf.tick(t);
    }
    assert_eq!(engine.perf.gaps(1001, 1505), vec![(1021, 1500)]);
    assert_eq!(busy(&engine.perf, 1505), Some(0.3));
    assert_eq!(engine.perf.count(1001, 1505), 25);
}

#[test]
fn a_restart_keeps_only_the_last_hour_of_seconds() {
    let data = tempfile::tempdir().unwrap();
    {
        let perf = perf_in(data.path(), u64::MAX);
        for t in 0..=5000 {
            perf.tick(t);
        }
    }
    let perf = perf_in(data.path(), u64::MAX);
    assert_eq!(perf.count(0, 5000), 3600);
    assert!(perf.at(Moment::At(1400)).is_none());
    assert!(perf.at(Moment::At(1401)).is_some());
    // The logs of hours wholly older than the hour are gone.
    let hours = fs::read_dir(data.path())
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("seconds-"))
        .count();
    assert!(hours <= 2, "{hours} hour logs kept");
}

/// Ticks two seconds at the start of every hour from `from_hour` to `to_hour`: one sample
/// each, rolled up when the next hour's arrives.
fn hourly(perf: &Perf, from_hour: i64, to_hour: i64) {
    for hour in from_hour..=to_hour {
        perf.tick(hour * 3600);
        perf.tick(hour * 3600 + 1);
    }
}

#[test]
fn minute_rollups_cover_thirty_days() {
    let data = tempfile::tempdir().unwrap();
    let perf = perf_in(data.path(), u64::MAX);
    let days = 40;
    hourly(&perf, 0, days * 24);
    let end = days * 24 * 3600;
    let minutes = perf.minutes(0, end);
    let oldest = minutes.first().expect("rollups").time;
    let newest = minutes.last().unwrap().time;
    // The newest hour's minute is not finished yet; the one before it is.
    assert_eq!(newest, end - 3600);
    assert!(newest - oldest >= MINUTES_SPAN - 86_400, "rollups span {} s", newest - oldest);
    assert!(oldest > newest - MINUTES_SPAN - 86_400, "rollups older than 30 days kept");
    let m = &minutes[minutes.len() - 1];
    assert_eq!(m.seconds, 1);
    assert_eq!(m.cpu, Some(0.3));
    assert_eq!(m.cpu_peak, Some(0.3));

    // They survive a restart.
    drop(perf);
    let perf = perf_in(data.path(), u64::MAX);
    assert_eq!(perf.minutes(0, end), minutes);
}

#[test]
fn the_cap_drops_the_oldest_first() {
    let data = tempfile::tempdir().unwrap();
    let cap = 40_000;
    let perf = perf_in(data.path(), cap);
    hourly(&perf, 0, 20 * 24);
    let size: u64 = fs::read_dir(data.path())
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum();
    assert!(size <= cap, "{size} bytes on disk");
    let minutes = perf.minutes(0, i64::MAX);
    let newest = minutes.last().expect("rollups").time;
    assert_eq!(newest, 20 * 24 * 3600 - 3600);
    // Kept rollups are the newest run, nothing older left behind a dropped day.
    assert!(minutes.first().unwrap().time > 3600 * 24);
    assert!(minutes.windows(2).all(|w| w[1].time - w[0].time == 3600));
}

#[test]
fn a_member_cut_short_by_a_crash_ends_its_log_there() {
    let data = tempfile::tempdir().unwrap();
    {
        let perf = perf_in(data.path(), u64::MAX);
        for t in 100..=110 {
            perf.tick(t);
        }
    }
    let log = fs::read_dir(data.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("seconds-"))
        .unwrap();
    // A crash in the middle of writing the next minute's member: half of a copy of the first.
    let mut bytes = fs::read(&log).unwrap();
    let half = bytes[..bytes.len() / 2].to_vec();
    bytes.extend_from_slice(&half);
    fs::write(&log, bytes).unwrap();
    let perf = perf_in(data.path(), u64::MAX);
    assert_eq!(perf.count(100, 111), 10);
    // Recording goes on in a log of its own.
    perf.tick(112);
    perf.tick(113);
    drop(perf);
    let perf = perf_in(data.path(), u64::MAX);
    assert_eq!(perf.count(100, 113), 11);
}
