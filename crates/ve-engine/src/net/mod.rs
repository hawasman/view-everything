//! The Network Module (#38): each interface's bytes received and sent, read with the
//! Performance recorder's counters every second and kept in the same samples, so they share
//! its one-hour Timeline and the Moment. An interface that goes away keeps its history: the
//! samples taken while it was there still hold it. Open TCP and UDP connections (#52) are read
//! with the process table every two seconds, each with the process holding it where that can
//! be read; a sample keeps the top [`RETAINED`], the live view lists them all.
//!
//! Traffic (#71, #72, #128) comes from the same reading, without privileges: on Linux the
//! kernel counts each TCP socket's bytes and tells any user (`sock_diag`, what `ss -ti`
//! shows), and the user's own Processes are found holding them. So it is TCP only, and only
//! the user's own Processes: UDP and other users' Processes need administrator rights and are
//! not read. It is kept per Program (the executable a Process runs) and Destination (the
//! remote address); see [`traffic`]. A sample keeps the Flows that moved bytes, the top
//! [`RETAINED`]; the live view lists every one. [`Net::traffic`] sums a Span and
//! [`NetSample::traffic`] holds one Moment. A Destination is named by the name a Program asked
//! DNS for where the requested-names monitor runs ([`requested`], a Permission), else by its
//! reverse-DNS name looked up off the caller's thread ([`Net::destination_name`]).

#[cfg(target_os = "linux")]
mod diag;
pub mod fixture;
mod graph;
pub mod helper;
mod linux;
pub mod marks;
pub mod names;
pub mod requested;
pub mod traffic;

pub(crate) use linux::{interface_counters, sockets};
pub use marks::New;
pub use traffic::{Bytes, DestinationTraffic, Flow, Owners, ProgramTraffic, SpanTraffic, TcpBytes, Traffic};
pub(crate) use traffic::{TcpCounters, keep_traffic, roll_up};

use crate::perf::{self, Perf, ProcessCountersTable, ProcessId, Reading, Sample, delta};
use crate::timeline::Moment;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use traffic::tables_read;

/// One interface's cumulative byte counts as a backend reads them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterfaceCounters {
    /// The same `Arc` in every reading, so samples share one copy of each name.
    pub name: Arc<str>,
    pub received: u64,
    pub sent: u64,
}

/// One interface in a sample: the bytes it moved since the previous reading, `seconds` before.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Interface {
    pub name: Arc<str>,
    /// Unknown for an interface that just appeared, or whose counter was reset.
    pub received: Reading<u64>,
    pub sent: Reading<u64>,
    pub seconds: u32,
}

impl Interface {
    /// Bytes received per second.
    pub fn receive_rate(&self) -> Reading<u64> {
        self.per_second(&self.received)
    }

    /// Bytes sent per second.
    pub fn send_rate(&self) -> Reading<u64> {
        self.per_second(&self.sent)
    }

    fn per_second(&self, bytes: &Reading<u64>) -> Reading<u64> {
        bytes.value().map(|b| b / u64::from(self.seconds.max(1))).into()
    }
}

/// The interfaces of a sample from the readings `prev` and `now`, `seconds` apart. An
/// interface only `prev` had is gone: it is not in this sample.
pub(crate) fn interfaces(seconds: i64, prev: &[InterfaceCounters], now: &[InterfaceCounters]) -> Vec<Interface> {
    now.iter()
        .map(|n| {
            let before = prev.iter().find(|p| p.name == n.name);
            Interface {
                name: n.name.clone(),
                received: before.and_then(|p| delta(p.received, n.received)).into(),
                sent: before.and_then(|p| delta(p.sent, n.sent)).into(),
                seconds: u32::try_from(seconds.max(1)).unwrap_or(u32::MAX),
            }
        })
        .collect()
}

/// The network at one second.
#[derive(Clone, Debug, PartialEq)]
pub struct NetSample {
    /// Unix seconds.
    pub time: i64,
    pub interfaces: Reading<Vec<Interface>>,
    /// The open connections as of this second (read every two seconds): every one for Live,
    /// the kept top [`RETAINED`] for a past second.
    pub connections: Reading<Arc<Connections>>,
    /// Traffic per Program and Destination as of this second (read every two seconds): every
    /// Flow for Live, the kept top [`RETAINED`] that moved bytes for a past second.
    /// Unsupported where per-socket counts cannot be read, and for a run's first reading,
    /// which has nothing to count from.
    pub traffic: Reading<Arc<Traffic>>,
}

/// One interface over a stretch of the Timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceSummary {
    pub name: Arc<str>,
    /// Bytes moved in the seconds that were recorded with a known count (not an interface's
    /// first second, nor one whose counter was reset); `None` while no second had one.
    pub received: Option<u64>,
    pub sent: Option<u64>,
    /// The last second it was there.
    pub last_seen: i64,
}

/// Interfaces over a stretch of the Timeline, including those that went away during it.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// Seconds in the stretch with a network reading.
    pub seconds: usize,
    /// By name.
    pub interfaces: Vec<InterfaceSummary>,
    /// How many distinct connections (protocol, local and remote address) the kept samples of
    /// the stretch hold; `None` when none of its seconds has a connection reading.
    pub connections: Option<u32>,
    /// What each Program moved in the stretch (see [`Net::traffic`]); `None` when none of its
    /// seconds has a traffic reading.
    pub traffic: Option<SpanTraffic>,
}

impl Summary {
    /// The interface that moved the most bytes, either way.
    pub fn busiest(&self) -> Option<&InterfaceSummary> {
        self.interfaces.iter().filter(|i| i.moved() > 0).max_by_key(|i| i.moved())
    }

    /// The Program that moved the most bytes, either way.
    pub fn top_program(&self) -> Option<&ProgramTraffic> {
        self.traffic.as_ref()?.top()
    }
}

impl InterfaceSummary {
    /// Bytes received plus sent, counting an unknown total as none: for ranking, not showing.
    pub fn moved(&self) -> u64 {
        self.received.unwrap_or(0) + self.sent.unwrap_or(0)
    }
}

/// How long an executable's Owner is taken as found: a Sync can find Owners after it.
const OWNER_FRESH: Duration = Duration::from_secs(60);

/// Executables whose Owners are kept at most.
const OWNERS_SEEN: usize = 1024;

/// The Owner found for an executable, if any, and when.
type OwnerSeen = (Option<Arc<str>>, Instant);

/// The engine's handle on Network samples (`net.live`, `net.at`, `net.summary`): a view of the
/// Performance recorder's Timeline, which records them.
pub struct Net {
    store: Arc<perf::Store>,
    owners: Option<Owners>,
    /// The Owners `owners` found, and when, by executable.
    owners_seen: Mutex<HashMap<Arc<str>, OwnerSeen>>,
    names: names::Names,
    /// The names Programs asked DNS for, while the requested-names monitor runs.
    pub(crate) requested: Arc<requested::Requested>,
    pub(crate) monitor: Mutex<Option<requested::Monitor>>,
    /// The rollups last read for [`Net::traffic`].
    minutes: Mutex<Option<MinuteCache>>,
    /// The rollups folded for the marks ([`Net::spikes`], [`Net::new_marks`]).
    marks: Mutex<marks::Marks>,
    /// The rollups last read for [`Net::graph`].
    graph: graph::GraphCache,
}

/// A spike (see [`marks`]): a run of minutes that moved more than the week's 99th percentile
/// and at least 10 MB, with the Program that moved the most in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spike {
    /// The first minute's start (Unix seconds).
    pub from: i64,
    /// The last minute's last second.
    pub to: i64,
    /// What every Program moved in it.
    pub moved: Bytes,
    /// The Program that moved the most in it, with its Destinations, the most first.
    pub top: Option<ProgramTraffic>,
    /// The name of the top Program's top Destination, where it has one.
    pub destination_name: Option<Arc<str>>,
}

impl Spike {
    /// The Destination the top Program moved the most with.
    pub fn destination(&self) -> Option<&DestinationTraffic> {
        self.top.as_ref()?.destinations.first()
    }
}

/// The rollups read for one Span's whole minutes, and how many had been written then.
struct MinuteCache {
    first: i64,
    last: i64,
    written: u64,
    minutes: Arc<Vec<perf::Minute>>,
}

impl Net {
    /// The Network view of `perf`'s samples, its Programs under no Owner.
    pub fn new(perf: &Perf) -> Net {
        Net::with_owners(perf, None)
    }

    /// The Network view of `perf`'s samples, each Program shown under the Owner `owners` finds
    /// for its executable.
    pub fn with_owners(perf: &Perf, owners: Option<Owners>) -> Net {
        Net {
            store: perf.store(),
            owners,
            marks: Mutex::default(),
            owners_seen: Mutex::new(HashMap::new()),
            names: names::Names::reverse_dns(),
            requested: Arc::default(),
            monitor: Mutex::new(None),
            minutes: Mutex::new(None),
            graph: graph::GraphCache::default(),
        }
    }

    /// The newest second's network, if any second of the last hour was recorded.
    pub fn live(&self) -> Option<NetSample> {
        self.at(Moment::Live)
    }

    /// The network shown at `moment`: the newest for Live, that second's for a time. `None`
    /// is a gap.
    pub fn at(&self, moment: Moment) -> Option<NetSample> {
        self.store.timeline_live(|timeline, live, live_traffic| {
            let (sample, connections, traffic) = match moment {
                Moment::Live => {
                    let sample = timeline.latest()?.1;
                    (sample, live.cloned().into(), live_traffic.cloned().into())
                }
                Moment::At(time) => {
                    let sample = timeline.at(time)?;
                    (sample, sample.connections.clone(), sample.traffic.clone())
                }
            };
            Some(NetSample {
                time: sample.time,
                interfaces: sample.network.clone(),
                connections,
                traffic,
            })
        })
    }

    /// Every interface seen from `from` to `to` (inclusive), with what it moved then, how
    /// many connections were kept then and what each Program moved (see [`Net::traffic`]).
    pub fn summary(&self, from: i64, to: i64) -> Summary {
        // The connection tables are taken from under the lock, so counting them never holds up
        // the recorder.
        let (mut summary, tables) = self.store.timeline(|timeline| {
            let mut summary = Summary {
                seconds: 0,
                interfaces: Vec::new(),
                connections: None,
                traffic: None,
            };
            let mut tables: Vec<Arc<Connections>> = Vec::new();
            for (time, sample) in timeline.range(from, to) {
                // Consecutive seconds share one table until the next is read.
                if let Reading::Value(table) = &sample.connections
                    && tables.last().is_none_or(|l| !Arc::ptr_eq(l, table))
                {
                    tables.push(table.clone());
                }
                let Reading::Value(interfaces) = &sample.network else { continue };
                summary.seconds += 1;
                for i in interfaces {
                    let at = match summary.interfaces.binary_search_by(|s| s.name.cmp(&i.name)) {
                        Ok(at) => at,
                        Err(at) => {
                            summary.interfaces.insert(
                                at,
                                InterfaceSummary {
                                    name: i.name.clone(),
                                    received: None,
                                    sent: None,
                                    last_seen: time,
                                },
                            );
                            at
                        }
                    };
                    let s = &mut summary.interfaces[at];
                    add(&mut s.received, i.received.value());
                    add(&mut s.sent, i.sent.value());
                    s.last_seen = time;
                }
            }
            (summary, tables)
        });
        if !tables.is_empty() {
            summary.connections = Some(u32::try_from(distinct(&tables)).unwrap_or(u32::MAX));
        }
        summary.traffic = self.traffic(from, to);
        summary
    }

    /// What each Program moved with each Destination from `from` to `to` (inclusive), the
    /// most first; `None` when no second then has a traffic reading (not recorded, or not
    /// readable on this platform). Whole minutes older than the last hour's seconds read the
    /// per-minute rollups on disk (ADR-0019), so a Span reaches back 30 days; each keeps the
    /// top Programs and Destinations, the rest summed in [`SpanTraffic::other`]. The other
    /// seconds read the tables of the last hour, each keeping the top [`RETAINED`] Flows. For
    /// the rates at one Moment, read [`NetSample::traffic`] from [`Net::at`] and group it with
    /// [`Net::programs`].
    pub fn traffic(&self, from: i64, to: i64) -> Option<SpanTraffic> {
        // The whole minutes of the Span: their first and last starts. Those the Timeline still
        // holds read its seconds, which keep more Flows than a rollup; the minute it holds only
        // part of reads its rollup.
        let oldest = self.store.timeline(|t| t.range(i64::MIN, i64::MAX).next().map(|(t, _)| t));
        let first = (from + 59).div_euclid(60) * 60;
        let mut last = (to + 1).div_euclid(60) * 60 - 60;
        if let Some(oldest) = oldest {
            last = last.min(oldest.div_euclid(60) * 60);
        }
        let minutes = self.minutes(first, last);
        let rolled: HashSet<i64> = minutes.iter().map(|m| m.time).collect();
        let tables: Vec<Arc<Traffic>> = self
            .store
            .timeline(|timeline| tables_read(timeline, from, to))
            .into_iter()
            .filter(|t| !rolled.contains(&(t.time.div_euclid(60) * 60)))
            .collect();
        let rollups: Vec<&Vec<Flow>> = minutes.iter().filter_map(|m| m.flows.as_ref()).collect();
        if tables.is_empty() && rollups.is_empty() {
            return None;
        }
        let flows = tables.iter().flat_map(|t| &t.flows).chain(rollups.into_iter().flatten());
        let other = minutes.iter().fold(Bytes::default(), |o, m| Bytes {
            received: o.received + m.other.received,
            sent: o.sent + m.other.sent,
        });
        Some(SpanTraffic {
            programs: traffic::programs(flows, |exe| self.owner(exe)),
            other,
        })
    }

    /// The spikes (see [`marks`]) whose minutes start from `from` to `to` (inclusive), oldest
    /// first, each with the Program that moved the most in it and its top Destination's name.
    /// Read from the per-minute rollups, so a minute counts once it is rolled up.
    pub fn spikes(&self, from: i64, to: i64) -> Vec<Spike> {
        let runs = self.folded_marks(to).spikes(from, to);
        runs.into_iter()
            .map(|run| {
                let minutes = self.store.minutes(run.from, run.to);
                let flows = minutes.iter().filter_map(|m| m.flows.as_ref()).flatten();
                let top = traffic::programs(flows, |exe| self.owner(exe)).into_iter().next();
                let mut spike = Spike {
                    from: run.from,
                    to: run.to,
                    moved: run.moved,
                    top,
                    destination_name: None,
                };
                spike.destination_name = spike.destination().and_then(|d| self.destination_name_at(d.address, run.from));
                spike
            })
            .collect()
    }

    /// The newest spike of the 24 hours up to `now`.
    pub fn latest_spike(&self, now: i64) -> Option<Spike> {
        self.spikes(now - 86_400 + 1, now).pop()
    }

    /// The new Programs and new Destinations (see [`marks`]) of the minutes starting from
    /// `from` to `to` (inclusive), oldest first.
    pub fn new_marks(&self, from: i64, to: i64) -> Vec<New> {
        self.folded_marks(to).new_marks(from, to)
    }

    /// Forgets the folded marks, so the next read folds every rollup of the 30 days again:
    /// for after rollups older than the newest folded were written ([`Perf::import_minutes`]),
    /// which folding on from the newest would never see.
    pub fn refold_marks(&self) {
        *self.marks.lock() = marks::Marks::default();
    }

    /// The marks with every rollup of the 30 days up to `now` folded in: the first call reads
    /// them all, later ones only those written since.
    fn folded_marks(&self, now: i64) -> parking_lot::MutexGuard<'_, marks::Marks> {
        let mut marks = self.marks.lock();
        let first = marks.through().map_or(now - perf::MINUTES_SPAN, |t| t + 60);
        let last = now.div_euclid(60) * 60;
        if first <= last {
            for minute in self.store.minutes(first, last) {
                marks.fold(&minute);
            }
        }
        marks
    }

    /// `traffic`'s Flows per Program, each with its Owner and Destinations, the most first.
    pub fn programs(&self, traffic: &Traffic) -> Vec<ProgramTraffic> {
        traffic::programs(&traffic.flows, |exe| self.owner(exe))
    }

    /// The Owner of executable `exe`, where it has one. Asked of the Index once per executable
    /// a minute, so a page drawing its rows every frame does not take the Index's lock each
    /// time.
    fn owner(&self, exe: &str) -> Option<Arc<str>> {
        let owners = self.owners.as_ref()?;
        let now = Instant::now();
        if let Some((owner, at)) = self.owners_seen.lock().get(exe)
            && now.duration_since(*at) < OWNER_FRESH
        {
            return owner.clone();
        }
        let owner = owners(exe);
        let mut seen = self.owners_seen.lock();
        if seen.len() >= OWNERS_SEEN {
            seen.clear();
        }
        seen.insert(exe.into(), (owner.clone(), now));
        owner
    }

    /// The rollups on disk of the minutes starting `first` to `last`. A page asks for the same
    /// Span every frame, so the logs are read again only once the Span moved or a minute was
    /// rolled up since.
    fn minutes(&self, first: i64, last: i64) -> Arc<Vec<perf::Minute>> {
        if first > last {
            return Arc::default();
        }
        let written = self.store.minutes_written();
        let mut cache = self.minutes.lock();
        if let Some(c) = cache.as_ref().filter(|c| (c.first, c.last, c.written) == (first, last, written)) {
            return c.minutes.clone();
        }
        let minutes = Arc::new(self.store.minutes(first, last));
        *cache = Some(MinuteCache {
            first,
            last,
            written,
            minutes: minutes.clone(),
        });
        minutes
    }

    /// The name of Destination `address`: the name a Program last asked DNS for that answered
    /// with it (requested-names monitor), else its reverse-DNS name if it was looked up and
    /// found. Never waits: the first reverse-DNS ask starts a lookup on a thread of its own and
    /// answers `None` (show the address); a later ask answers what it found. Ask only for the
    /// rows being shown.
    pub fn destination_name(&self, address: IpAddr) -> Option<Arc<str>> {
        self.requested.latest(address).or_else(|| self.names.name(address))
    }

    /// [`Net::destination_name`] at `time` (Unix seconds): the name last asked for up to then.
    pub fn destination_name_at(&self, address: IpAddr, time: i64) -> Option<Arc<str>> {
        self.requested.name_at(address, time).or_else(|| self.names.name(address))
    }

    /// Whether any recorded second has a network reading: the rail shows Network only then.
    pub fn has_samples(&self) -> bool {
        self.store
            .timeline(|t| t.latest().is_some_and(|(_, s)| matches!(s.network, Reading::Value(_))))
    }

    /// `from` to `to` (inclusive) cut into `buckets` equal slices, each with the highest total
    /// rate (received plus sent, bytes per second) of its samples, or `None` where no sample
    /// has one: a gap.
    pub fn peaks(&self, from: i64, to: i64, buckets: usize) -> Vec<Option<u64>> {
        self.store.peaks(from, to, buckets, total_rate)
    }

    /// How many seconds from `from` to `to` (inclusive) have a network reading.
    pub fn count(&self, from: i64, to: i64) -> usize {
        self.store
            .timeline(|t| t.range(from, to).filter(|(_, s)| matches!(s.network, Reading::Value(_))).count())
    }
}

/// Received plus sent over every interface, in bytes per second; unknown if none is known.
fn total_rate(sample: &Sample) -> Option<u64> {
    let interfaces = sample.network.value()?;
    interfaces
        .iter()
        .flat_map(|i| [i.receive_rate(), i.send_rate()])
        .filter_map(|r| r.value().copied())
        .reduce(|a, b| a + b)
}

/// Adds a known count to a total, which becomes known with it.
fn add(total: &mut Option<u64>, count: Option<&u64>) {
    if let Some(&count) = count {
        *total = Some(total.unwrap_or(0) + count);
    }
}

/// How many distinct connections (protocol, local and remote address) `tables` hold. A
/// connection unchanged since the table before is the same `Arc` there, at the same place in
/// the order (see [`connections`]), so only the ones new to a table are hashed.
fn distinct(tables: &[Arc<Connections>]) -> usize {
    let mut seen: HashSet<(Protocol, SocketAddr, SocketAddr)> = HashSet::new();
    let mut before: &[Arc<Connection>] = &[];
    for table in tables {
        let mut at = 0;
        for c in &table.list {
            while before.get(at).is_some_and(|b| !Arc::ptr_eq(b, c) && order(b, c).is_lt()) {
                at += 1;
            }
            if before.get(at).is_some_and(|b| Arc::ptr_eq(b, c)) {
                at += 1;
            } else {
                seen.insert(c.key());
            }
        }
        before = &table.list;
    }
    seen.len()
}

/// The order of a connection table: most worth keeping first (see [`State`]), then by
/// protocol and address.
fn order(a: &Connection, b: &Connection) -> std::cmp::Ordering {
    a.state.rank().cmp(&b.state.rank()).then_with(|| a.key().cmp(&b.key()))
}

/// Connections a sample keeps: the most active by state (see [`State`]); and the Flows a
/// sample's Traffic keeps, the most bytes first. A UDP socket's bytes, and other users', are
/// not readable without administrator rights, so bytes cannot rank connections.
pub const RETAINED: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum Protocol {
    Tcp,
    Udp,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Tcp => "TCP",
            Protocol::Udp => "UDP",
        }
    }
}

/// A socket's state, as the kernel numbers it in `/proc/net/tcp`. UDP has no handshake: a
/// UDP socket is [`State::Established`] once it has a remote end, [`State::Close`] otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum State {
    Established,
    SynSent,
    SynReceived,
    FinWait1,
    FinWait2,
    TimeWait,
    Close,
    CloseWait,
    LastAck,
    Listen,
    Closing,
    NewSynReceived,
    /// A number this reader does not know.
    Other(u8),
}

impl State {
    /// The state the kernel numbers `code`.
    pub fn from_code(code: u8) -> State {
        match code {
            0x01 => State::Established,
            0x02 => State::SynSent,
            0x03 => State::SynReceived,
            0x04 => State::FinWait1,
            0x05 => State::FinWait2,
            0x06 => State::TimeWait,
            0x07 => State::Close,
            0x08 => State::CloseWait,
            0x09 => State::LastAck,
            0x0A => State::Listen,
            0x0B => State::Closing,
            0x0C => State::NewSynReceived,
            other => State::Other(other),
        }
    }

    /// What the state means for a socket of `protocol`, in a few words.
    pub fn label(self, protocol: Protocol) -> &'static str {
        match (protocol, self) {
            (Protocol::Udp, State::Established) => "connected",
            (Protocol::Udp, State::Close) => "open",
            (_, State::Established) => "established",
            (_, State::SynSent) => "connecting",
            (_, State::SynReceived | State::NewSynReceived) => "accepting",
            (_, State::Listen) => "listening",
            (_, State::FinWait1 | State::FinWait2 | State::Closing | State::LastAck | State::CloseWait) => "closing",
            (_, State::TimeWait) => "time wait",
            (_, State::Close) => "closed",
            (_, State::Other(_)) => "unknown state",
        }
    }

    /// How much a connection in this state is worth keeping, lowest first: open
    /// conversations, then ones starting, then ones ending, then sockets waiting for one.
    fn rank(self) -> u8 {
        match self {
            State::Established => 0,
            State::SynSent | State::SynReceived | State::NewSynReceived => 1,
            State::FinWait1 | State::FinWait2 | State::Closing | State::LastAck | State::CloseWait => 2,
            State::Listen | State::Close => 3,
            State::TimeWait => 4,
            State::Other(_) => 5,
        }
    }
}

/// Which process holds a socket, as a backend finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketHolder {
    Pid(u32),
    /// No process: the kernel is finishing a closed connection (a socket without an inode).
    Nobody,
    /// A process that cannot be read (another user's) holds it, or it could not be found.
    Unknown,
}

/// One socket as a backend reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Socket {
    pub protocol: Protocol,
    pub local: SocketAddr,
    /// Unspecified (`0.0.0.0:0`, `[::]:0`) while it has no remote end.
    pub remote: SocketAddr,
    pub state: State,
    pub holder: SocketHolder,
    /// The kernel's number for the socket, 0 for one without (closed, the kernel finishing it).
    pub inode: u64,
    /// A TCP socket's cumulative bytes, where the kernel's count can be read.
    pub bytes: Option<TcpBytes>,
    /// The executable the holder runs, where it can be read: its Program.
    pub program: Option<Arc<str>>,
}

/// Each process of `table` by PID, with its name.
fn holders(table: Option<&ProcessCountersTable>) -> HashMap<u32, (ProcessId, &Arc<str>)> {
    table
        .map(|t| t.processes.iter().map(|p| (p.id.pid, (p.id, &p.name))).collect())
        .unwrap_or_default()
}

/// The process holding a connection (not an Owner: that is what a folder belongs to).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Holder {
    Process {
        id: ProcessId,
        /// Shared with the process table.
        name: Arc<str>,
    },
    /// No process: the kernel is finishing a closed connection.
    Nobody,
    /// A process that cannot be read holds it: never "nobody".
    Unknown,
}

/// One open connection or listening socket.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Connection {
    pub protocol: Protocol,
    pub local: SocketAddr,
    /// Unspecified (`0.0.0.0:0`, `[::]:0`) while it has no remote end.
    pub remote: SocketAddr,
    pub state: State,
    pub holder: Holder,
}

impl Connection {
    /// Whether it has a remote end.
    pub fn has_remote(&self) -> bool {
        !self.remote.ip().is_unspecified() || self.remote.port() != 0
    }

    /// What tells it apart from every other connection open at the same time.
    fn key(&self) -> (Protocol, SocketAddr, SocketAddr) {
        (self.protocol, self.local, self.remote)
    }
}

/// The connections open at one reading, most worth keeping first (see [`State`]), then by
/// protocol and address. A connection still open at the next reading is the same `Arc` there,
/// so the hour's tables share one copy of each.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Connections {
    pub list: Vec<Arc<Connection>>,
}

impl Connections {
    /// Bytes the table holds, for the memory budget, counting only the connections not in
    /// `counted` (which collects them); process names are shared, so not counted.
    pub fn heap_size(&self, counted: &mut HashSet<*const Connection>) -> usize {
        let own = self.list.iter().filter(|c| counted.insert(Arc::as_ptr(c))).count();
        size_of::<Self>() + self.list.capacity() * size_of::<Arc<Connection>>() + own * (size_of::<Connection>() + 2 * size_of::<usize>())
    }
}

/// The connections of `sockets`, each with its holder found in the process table `table` read
/// with it; a holder missing from the table (it started or ended between the two) is unknown.
/// A connection unchanged since `prev` (the previous reading) is its `Arc` there.
pub(crate) fn connections(sockets: Vec<Socket>, table: Option<&ProcessCountersTable>, prev: Option<&Connections>) -> Connections {
    let by_pid = holders(table);
    let before: HashMap<_, &Arc<Connection>> = prev.map_or_else(HashMap::new, |p| p.list.iter().map(|c| (c.key(), c)).collect());
    let mut list: Vec<Arc<Connection>> = sockets
        .into_iter()
        .map(|s| {
            let connection = Connection {
                protocol: s.protocol,
                local: s.local,
                remote: s.remote,
                state: s.state,
                holder: match s.holder {
                    SocketHolder::Pid(pid) => by_pid
                        .get(&pid)
                        .map_or(Holder::Unknown, |&(id, name)| Holder::Process { id, name: name.clone() }),
                    SocketHolder::Nobody => Holder::Nobody,
                    SocketHolder::Unknown => Holder::Unknown,
                },
            };
            match before.get(&connection.key()) {
                Some(&same) if **same == connection => same.clone(),
                _ => Arc::new(connection),
            }
        })
        .collect();
    list.sort_by(|a, b| order(a, b));
    Connections { list }
}

/// The live table and the kept top [`RETAINED`] of a new reading `now`, reusing the previous
/// tables (`live`, `kept`) where nothing changed, so unchanged seconds share one copy.
pub(crate) fn keep(
    now: Connections,
    live: Option<&Arc<Connections>>,
    kept: Option<&Arc<Connections>>,
) -> (Arc<Connections>, Arc<Connections>) {
    let same = |a: &[Arc<Connection>], b: &[Arc<Connection>]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b));
    let reuse = |prev: Option<&Arc<Connections>>, list: &[Arc<Connection>]| prev.filter(|p| same(&p.list, list)).cloned();
    let retained = &now.list[..now.list.len().min(RETAINED)];
    let kept = reuse(kept, retained).unwrap_or_else(|| Arc::new(Connections { list: retained.to_vec() }));
    let live = reuse(live, &now.list).unwrap_or_else(|| {
        if now.list.len() == kept.list.len() {
            kept.clone()
        } else {
            Arc::new(now)
        }
    });
    (live, kept)
}
