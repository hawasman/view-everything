//! The Timeline on disk (ADR-0019): append-only logs of JSON lines in a folder beside the
//! Index, each written as a run of gzip members. Per-second samples go to a log per hour and
//! run, one member a minute, and are kept for the last hour; per-minute rollups go to a log per
//! day and run, one member each, and are kept for 30 days. The folder is capped at [`CAP`]
//! bytes, the oldest log dropped first. A member cut short by a crash ends its log there.

use super::{ProcessId, Processes, Reading, SPAN, Sample};
use crate::net::{Bytes, Connections, Flow, Traffic};
use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The most bytes the Timeline folder takes.
pub const CAP: u64 = 200 * 1024 * 1024;

/// How long per-minute rollups are kept: 30 days.
pub const MINUTES_SPAN: i64 = 30 * 86_400;

/// The processes a rollup keeps, by CPU.
const TOP: usize = 10;

/// The Program and Destination pairs a rollup keeps, by bytes moved.
const TOP_FLOWS: usize = 20;

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;
const SECONDS: &str = "seconds-";
const MINUTES: &str = "minutes-";
const SUFFIX: &str = ".jsonl.gz";

/// One minute of the Timeline, boiled down from its seconds. What no second read stays
/// `None`, never zero.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Minute {
    /// Unix seconds of the minute's start.
    pub time: i64,
    /// Seconds of the minute with a sample.
    pub seconds: u32,
    /// Mean and highest busy share of the machine's CPU, 0 to 1.
    pub cpu: Option<f32>,
    pub cpu_peak: Option<f32>,
    /// Mean share of memory taken by programs, 0 to 1.
    pub memory: Option<f32>,
    /// Bytes read and written by every disk over the minute.
    pub disk_read: Option<u64>,
    pub disk_write: Option<u64>,
    /// Bytes received and sent by every network interface over the minute.
    pub received: Option<u64>,
    pub sent: Option<u64>,
    /// The busiest processes: mean CPU share over the minute's process tables.
    pub processes: Vec<MinuteProcess>,
    /// The Programs and Destinations that moved the most bytes over the minute, from the
    /// traffic tables read in it; `None` when none was read (or in a log written before Traffic
    /// was kept per Program).
    #[serde(default)]
    pub flows: Option<Vec<Flow>>,
    /// What the other Programs and Destinations moved.
    #[serde(default)]
    pub other: Bytes,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MinuteProcess {
    pub id: ProcessId,
    pub name: Arc<str>,
    pub cpu: f32,
}

/// A table of a second's record: written once, then `Same` while the next seconds share it.
#[derive(Serialize, Deserialize)]
enum Table<T> {
    Same,
    Unsupported,
    Value(T),
}

#[derive(Serialize)]
struct RecordOut<'a> {
    time: i64,
    cpu: &'a Reading<super::Cpu>,
    memory: &'a Reading<super::Memory>,
    disks: &'a Reading<Vec<super::Disk>>,
    gpu: &'a Reading<f32>,
    temperature: &'a Reading<f32>,
    power: &'a Reading<f32>,
    network: &'a Reading<Vec<crate::net::Interface>>,
    processes: Table<&'a Arc<Processes>>,
    connections: Table<&'a Arc<Connections>>,
    traffic: Table<&'a Arc<Traffic>>,
}

#[derive(Deserialize)]
struct RecordIn {
    time: i64,
    cpu: Reading<super::Cpu>,
    memory: Reading<super::Memory>,
    disks: Reading<Vec<super::Disk>>,
    gpu: Reading<f32>,
    temperature: Reading<f32>,
    power: Reading<f32>,
    network: Reading<Vec<crate::net::Interface>>,
    processes: Table<Arc<Processes>>,
    connections: Table<Arc<Connections>>,
    traffic: Table<Arc<Traffic>>,
}

/// `table` as written after `prev`'s: `Same` when it is the one `prev` holds.
fn table_out<'a, T>(table: &'a Reading<Arc<T>>, prev: Option<&Reading<Arc<T>>>) -> Table<&'a Arc<T>> {
    match (table, prev) {
        (Reading::Unsupported, _) => Table::Unsupported,
        (Reading::Value(t), Some(Reading::Value(p))) if Arc::ptr_eq(t, p) => Table::Same,
        (Reading::Value(t), _) => Table::Value(t),
    }
}

/// `table` as read after `prev`'s; `None` for a `Same` with nothing before it.
fn table_in<T>(table: Table<Arc<T>>, prev: Option<&Reading<Arc<T>>>) -> Option<Reading<Arc<T>>> {
    match table {
        Table::Unsupported => Some(Reading::Unsupported),
        Table::Value(t) => Some(Reading::Value(t)),
        Table::Same => prev.cloned(),
    }
}

/// An open log: its bucket (hour or day), path and file.
struct Log {
    bucket: i64,
    path: PathBuf,
    file: File,
}

/// The logs of one Timeline folder and the open ones.
pub(crate) struct Folder {
    dir: PathBuf,
    cap: u64,
    /// The open log of seconds, the minute of records not written to it yet and the sample
    /// last recorded in it.
    seconds: Option<Log>,
    buffer: Option<GzEncoder<Vec<u8>>>,
    last: Option<Arc<Sample>>,
    /// The open log of rollups.
    minutes: Option<Log>,
    /// The minute whose seconds are not rolled up yet.
    pending: Option<i64>,
}

/// The start of the stretch of `len` seconds holding `time`.
fn start_of(time: i64, len: i64) -> i64 {
    time.div_euclid(len) * len
}

/// The logs in `dir` with `prefix`, as (start, path), oldest first.
fn logs(dir: &Path, prefix: &str) -> Vec<(i64, PathBuf)> {
    let mut found: Vec<(i64, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let start = name.to_str()?.strip_prefix(prefix)?.strip_suffix(SUFFIX)?.parse().ok()?;
            Some((start, e.path()))
        })
        .collect();
    found.sort();
    found
}

/// Each line of `path` as a `T`, `None` where a line does not read as one, up to where a
/// crash cut a member short.
fn lines<T: serde::de::DeserializeOwned>(path: &Path) -> impl Iterator<Item = Option<T>> {
    File::open(path)
        .ok()
        .into_iter()
        .flat_map(|f| BufReader::new(MultiGzDecoder::new(BufReader::new(f))).lines())
        .map_while(Result::ok)
        .map(|l| serde_json::from_str(&l).ok())
}

/// `value` as one JSON line.
fn line<T: Serialize>(value: &T) -> Vec<u8> {
    let mut line = serde_json::to_vec(value).unwrap_or_default();
    line.push(b'\n');
    line
}

/// The open log of `bucket` in `open`, or a new one starting at `time` when that is another
/// bucket's (or none is open): a run never appends to a log an earlier run left, so a member
/// a crash cut short only ends that one. `true` when a new log was opened.
fn rotate(open: &mut Option<Log>, dir: &Path, prefix: &str, bucket: i64, time: i64) -> bool {
    if open.as_ref().is_some_and(|l| l.bucket == bucket) {
        return false;
    }
    let mut path = dir.join(format!("{prefix}{time}{SUFFIX}"));
    // Two runs started in the same second: the later one's log goes after the earlier.
    let mut time = time;
    while path.exists() {
        time += 1;
        path = dir.join(format!("{prefix}{time}{SUFFIX}"));
    }
    *open = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()
        .map(|file| Log { bucket, path, file });
    true
}

/// Appends `bytes` as one write, so a crash tears at most that member. Losing them to a full
/// disk is a gap, not an error worth stopping the recorder for.
fn append(log: &mut Option<Log>, bytes: &[u8]) {
    if let Some(log) = log {
        let _ = log.file.write_all(bytes);
    }
}

/// The samples of the newest hour in Timeline folder `dir`, oldest first, and the minute of
/// the newest rollup there.
pub(crate) fn load(dir: &Path) -> (Vec<Arc<Sample>>, Option<i64>) {
    let mut samples: Vec<Arc<Sample>> = Vec::new();
    for (_, path) in logs(dir, SECONDS) {
        let mut prev: Option<Arc<Sample>> = None;
        for record in lines::<RecordIn>(&path) {
            // A `Same` after an unreadable line would name the wrong table: skip until a full one.
            let Some(record) = record else {
                prev = None;
                continue;
            };
            let p = prev.as_deref();
            let (Some(processes), Some(connections), Some(traffic)) = (
                table_in(record.processes, p.map(|s| &s.processes)),
                table_in(record.connections, p.map(|s| &s.connections)),
                table_in(record.traffic, p.map(|s| &s.traffic)),
            ) else {
                continue;
            };
            let sample = Arc::new(Sample {
                time: record.time,
                cpu: record.cpu,
                memory: record.memory,
                disks: record.disks,
                gpu: record.gpu,
                temperature: record.temperature,
                power: record.power,
                processes,
                network: record.network,
                connections,
                traffic,
            });
            // A clock set back replaces what came after it, as on the Timeline.
            while samples.last().is_some_and(|s| s.time >= sample.time) {
                samples.pop();
            }
            samples.push(sample.clone());
            prev = Some(sample);
        }
    }
    if let Some(newest) = samples.last().map(|s| s.time) {
        samples.retain(|s| s.time > newest - SPAN);
    }
    let rolled = logs(dir, MINUTES)
        .last()
        .and_then(|(_, path)| lines::<Minute>(path).flatten().map(|m| m.time).max());
    (samples, rolled)
}

/// The minute holding second `time`.
pub(crate) fn minute_of(time: i64) -> i64 {
    start_of(time, 60)
}

impl Folder {
    /// The Timeline folder `dir` (made if missing), capped at `cap` bytes.
    pub(crate) fn new(dir: PathBuf, cap: u64) -> Folder {
        let _ = fs::create_dir_all(&dir);
        Folder {
            dir,
            cap,
            seconds: None,
            buffer: None,
            last: None,
            minutes: None,
            pending: None,
        }
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// The minute whose seconds are not rolled up yet, if any.
    pub(crate) fn pending(&self) -> Option<i64> {
        self.pending
    }

    /// Takes `minute`, loaded from disk, as the one not rolled up yet.
    pub(crate) fn set_pending(&mut self, minute: i64) {
        self.pending = Some(minute);
    }

    /// Records `sample` for its hour's log; it is written with the rest of its minute.
    pub(crate) fn write(&mut self, sample: &Arc<Sample>) {
        let hour = start_of(sample.time, HOUR);
        if self.seconds.as_ref().is_none_or(|l| l.bucket != hour) {
            self.flush();
            self.last = None;
            rotate(&mut self.seconds, &self.dir, SECONDS, hour, sample.time);
            for (start, path) in logs(&self.dir, SECONDS) {
                if start_of(start, HOUR) + HOUR <= sample.time - SPAN {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let prev = self.last.as_deref();
        let record = RecordOut {
            time: sample.time,
            cpu: &sample.cpu,
            memory: &sample.memory,
            disks: &sample.disks,
            gpu: &sample.gpu,
            temperature: &sample.temperature,
            power: &sample.power,
            network: &sample.network,
            processes: table_out(&sample.processes, prev.map(|s| &s.processes)),
            connections: table_out(&sample.connections, prev.map(|s| &s.connections)),
            traffic: table_out(&sample.traffic, prev.map(|s| &s.traffic)),
        };
        let buffer = self
            .buffer
            .get_or_insert_with(|| GzEncoder::new(Vec::new(), Compression::default()));
        // One write per record: the encoder compresses on every write it is handed.
        let _ = buffer.write_all(&line(&record));
        self.last = Some(sample.clone());
    }

    /// Writes the recorded seconds not on disk yet to their log, as one gzip member.
    pub(crate) fn flush(&mut self) {
        if let Some(bytes) = self.buffer.take().and_then(|b| b.finish().ok()) {
            append(&mut self.seconds, &bytes);
        }
    }

    /// The minute to roll up now that second `now` is read, if one is finished: the minute
    /// of the samples before `now`'s.
    pub(crate) fn finished_minute(&mut self, now: i64) -> Option<i64> {
        let minute = start_of(now, 60);
        let finished = self.pending.filter(|&p| p < minute);
        if finished.is_some() || self.pending.is_none() {
            self.pending = Some(minute);
        }
        finished
    }

    /// Appends the rollup of a finished minute to its day's log, then drops the days older
    /// than 30 days and, past the cap, the oldest logs.
    pub(crate) fn write_minute(&mut self, minute: &Minute) {
        let day = start_of(minute.time, DAY);
        if rotate(&mut self.minutes, &self.dir, MINUTES, day, minute.time) {
            for (start, path) in logs(&self.dir, MINUTES) {
                if start_of(start, DAY) + DAY <= minute.time - MINUTES_SPAN {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let mut member = GzEncoder::new(Vec::new(), Compression::default());
        let _ = member.write_all(&line(minute));
        if let Ok(bytes) = member.finish() {
            append(&mut self.minutes, &bytes);
        }
        self.enforce_cap();
    }

    /// Drops the oldest logs until the folder fits the cap; the open ones are never dropped.
    fn enforce_cap(&mut self) {
        let mut all: Vec<(i64, PathBuf, u64)> = [SECONDS, MINUTES]
            .into_iter()
            .flat_map(|prefix| logs(&self.dir, prefix))
            .map(|(start, path)| {
                let len = fs::metadata(&path).map_or(0, |m| m.len());
                (start, path, len)
            })
            .collect();
        all.sort_by_key(|(start, _, _)| *start);
        let mut total: u64 = all.iter().map(|(_, _, len)| len).sum();
        let open = |path: &PathBuf| [&self.seconds, &self.minutes].into_iter().flatten().any(|l| &l.path == path);
        for (_, path, len) in all {
            if total <= self.cap {
                break;
            }
            if !open(&path) && fs::remove_file(&path).is_ok() {
                total -= len;
            }
        }
    }
}

/// Writes `minutes` (oldest first) into Timeline folder `dir` (made if missing) as new logs of
/// rollups, one per day as the recorder writes them, each named after its first minute (later
/// if that name is taken), and returns the logs written. For rollups from elsewhere: the
/// recorder's own go through [`Folder::write_minute`].
pub(crate) fn import(dir: &Path, minutes: &[Minute]) -> std::io::Result<Vec<PathBuf>> {
    fs::create_dir_all(dir)?;
    let mut written = Vec::new();
    for day in minutes.chunk_by(|a, b| start_of(a.time, DAY) == start_of(b.time, DAY)) {
        let mut time = day[0].time;
        let mut path = dir.join(format!("{MINUTES}{time}{SUFFIX}"));
        while path.exists() {
            time += 1;
            path = dir.join(format!("{MINUTES}{time}{SUFFIX}"));
        }
        let mut log = GzEncoder::new(Vec::new(), Compression::default());
        for m in day {
            log.write_all(&line(m))?;
        }
        fs::write(&path, log.finish()?)?;
        written.push(path);
    }
    Ok(written)
}

/// The rollups in Timeline folder `dir` from `from` to `to` (inclusive, by minute start),
/// oldest first.
pub(crate) fn minutes(dir: &Path, from: i64, to: i64) -> Vec<Minute> {
    let mut found: Vec<Minute> = logs(dir, MINUTES)
        .into_iter()
        .filter(|(start, _)| start_of(*start, DAY) + DAY > from && *start <= to)
        .flat_map(|(_, path)| lines::<Minute>(&path).flatten().collect::<Vec<_>>())
        .filter(|m| (from..=to).contains(&m.time))
        .collect();
    found.sort_by_key(|m| m.time);
    found.dedup_by_key(|m| m.time);
    found
}

/// The rollup of `minute` from its seconds' samples; `None` when it has none.
pub(crate) fn roll_up(minute: i64, samples: &[Arc<Sample>]) -> Option<Minute> {
    if samples.is_empty() {
        return None;
    }
    let mean = |sum: f64, n: usize| (n > 0).then(|| (sum / n as f64) as f32);
    let (mut cpu, mut cpu_n, mut cpu_peak) = (0f64, 0, None::<f32>);
    let (mut memory, mut memory_n) = (0f64, 0);
    let (mut disk_read, mut disk_write, mut received, mut sent) = (None, None, None, None);
    let add = |total: &mut Option<u64>, v: Option<u64>| {
        if let Some(v) = v {
            *total = Some(total.unwrap_or(0) + v);
        }
    };
    let mut last_table = None;
    let mut tables = 0usize;
    let mut shares: HashMap<ProcessId, (f64, Arc<str>)> = HashMap::new();
    let mut traffic: Vec<Arc<Traffic>> = Vec::new();
    for s in samples {
        if let Some(&busy) = s.cpu.value().and_then(|c| c.busy.value()) {
            cpu += f64::from(busy);
            cpu_n += 1;
            cpu_peak = Some(cpu_peak.map_or(busy, |p| p.max(busy)));
        }
        if let Some(m) = s.memory.value().filter(|m| m.total > 0) {
            memory += m.used as f64 / m.total as f64;
            memory_n += 1;
        }
        if let Some(disks) = s.disks.value() {
            for d in disks {
                add(&mut disk_read, d.read.value().copied());
                add(&mut disk_write, d.write.value().copied());
            }
        }
        if let Some(interfaces) = s.network.value() {
            for i in interfaces {
                add(&mut received, i.received.value().copied());
                add(&mut sent, i.sent.value().copied());
            }
        }
        if let Reading::Value(table) = &s.processes
            && last_table != Some(table.time)
        {
            last_table = Some(table.time);
            tables += 1;
            for p in &table.list {
                if let Some(&share) = p.cpu.value() {
                    shares.entry(p.id).or_insert_with(|| (0., p.name.clone())).0 += f64::from(share);
                }
            }
        }
        if let Reading::Value(table) = &s.traffic
            && (minute..minute + 60).contains(&table.time)
            && traffic.last().is_none_or(|l| !Arc::ptr_eq(l, table))
        {
            traffic.push(table.clone());
        }
    }
    let mut processes: Vec<MinuteProcess> = shares
        .into_iter()
        .filter(|(_, (sum, _))| *sum > 0.)
        .map(|(id, (sum, name))| MinuteProcess {
            id,
            name,
            cpu: (sum / tables as f64) as f32,
        })
        .collect();
    processes.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(a.id.cmp(&b.id)));
    processes.truncate(TOP);
    let (flows, other) = match crate::net::roll_up(&traffic, TOP_FLOWS) {
        Some((flows, other)) => (Some(flows), other),
        None => (None, Bytes::default()),
    };
    Some(Minute {
        time: minute,
        seconds: samples.len() as u32,
        cpu: mean(cpu, cpu_n),
        cpu_peak,
        memory: mean(memory, memory_n),
        disk_read,
        disk_write,
        received,
        sent,
        processes,
        flows,
        other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A seconds record and a minute rollup as a log written before #128 holds them: Traffic
    /// per Process, not per Program.
    const OLD_TRAFFIC: &str = r#"{"seconds":2,"processes":[{"id":{"pid":3,"start":4},"name":"rsync","received":5,"sent":6}]}"#;

    #[test]
    fn a_log_written_before_traffic_per_program_still_loads() {
        let minute = format!(
            r#"{{"time":60,"seconds":60,"cpu":0.1,"cpu_peak":0.2,"memory":0.3,"disk_read":1,"disk_write":2,"received":3,"sent":4,"processes":[],"traffic":{}}}"#,
            serde_json::to_string(&serde_json::from_str::<serde_json::Value>(OLD_TRAFFIC).unwrap()["processes"]).unwrap()
        );
        let minute: Minute = serde_json::from_str(&minute).unwrap();
        assert_eq!((minute.time, minute.received, minute.flows), (60, Some(3), None));

        let table: Table<Arc<Traffic>> = serde_json::from_str(&format!(r#"{{"Value":{OLD_TRAFFIC}}}"#)).unwrap();
        let Table::Value(traffic) = table else { panic!("not a table") };
        assert_eq!((traffic.seconds, traffic.flows.len(), traffic.complete), (2, 0, false));
    }
}
