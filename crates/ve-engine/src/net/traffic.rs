//! Traffic (CONTEXT.md) per Program and Destination (#128). Each counted socket's bytes since
//! the previous reading go to the Program its holder runs (the executable, so every Process of
//! one program counts as one) and the Destination it reaches (the remote address). A reading's
//! table is a list of [`Flow`]s, one per Program and Destination; a Span's totals sum the
//! tables read in it, or the per-minute rollups (ADR-0019) for its whole minutes.

use super::{Protocol, Socket, SocketHolder, holders};
use crate::perf::{ProcessCountersTable, Reading, Sample};
use crate::timeline::Timeline;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;

/// One TCP socket's cumulative bytes as the kernel counts them since it opened: received, and
/// sent that the other end acknowledged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TcpBytes {
    pub received: u64,
    pub sent: u64,
}

/// Bytes received and sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bytes {
    pub received: u64,
    pub sent: u64,
}

impl Bytes {
    /// Received plus sent.
    pub fn moved(&self) -> u64 {
        self.received + self.sent
    }
}

/// What one Program moved with one Destination between two readings, or over a minute.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    /// The Program: its executable's path, or the Process's name where the executable cannot be
    /// read. One allocation per Program, shared by the readings that name it.
    pub program: Arc<str>,
    /// The Destination's address.
    pub destination: IpAddr,
    pub received: u64,
    pub sent: u64,
}

impl Flow {
    /// Bytes received plus sent.
    pub fn moved(&self) -> u64 {
        self.received + self.sent
    }
}

/// Traffic between two readings `seconds` apart: what each Program moved with each Destination
/// in that time, the most first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Traffic {
    /// The second it was read; 0 in a log written before Traffic was kept per Program.
    #[serde(default)]
    pub time: i64,
    pub seconds: u32,
    /// Empty in a log written before Traffic was kept per Program.
    #[serde(default)]
    pub flows: Vec<Flow>,
    /// Whether the administrator Permission's helper counted it: every protocol and every
    /// user's Processes. Otherwise TCP only, and only the user's own Processes.
    #[serde(default)]
    pub complete: bool,
}

impl Traffic {
    /// `bytes` moved over this table's seconds, per second.
    pub fn rate(&self, bytes: u64) -> u64 {
        bytes / u64::from(self.seconds.max(1))
    }

    /// The line that says what it leaves out: [`TCP_ONLY`](super::helper::TCP_ONLY) unless
    /// it is complete.
    pub fn scope(&self) -> Option<&'static str> {
        (!self.complete).then_some(super::helper::TCP_ONLY)
    }

    /// Its Flows per Program, with their Destinations, the most first; without Owners
    /// ([`Net::programs`](super::Net::programs) finds those).
    pub fn programs(&self) -> Vec<ProgramTraffic> {
        programs(&self.flows, |_| None)
    }

    /// Bytes it holds, for the memory budget; Program names are shared, so not counted.
    pub fn heap_size(&self) -> usize {
        size_of::<Self>() + self.flows.capacity() * size_of::<Flow>()
    }
}

/// What one Destination exchanged with a Program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationTraffic {
    pub address: IpAddr,
    pub received: u64,
    pub sent: u64,
}

impl DestinationTraffic {
    pub fn moved(&self) -> u64 {
        self.received + self.sent
    }
}

/// What one Program moved, in all and per Destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramTraffic {
    /// Its executable's path (or the Process's name where that cannot be read).
    pub program: Arc<str>,
    /// The Owner of the executable, where it has one.
    pub owner: Option<Arc<str>>,
    pub received: u64,
    pub sent: u64,
    /// The most first.
    pub destinations: Vec<DestinationTraffic>,
}

impl ProgramTraffic {
    pub fn moved(&self) -> u64 {
        self.received + self.sent
    }

    /// The executable's file name.
    pub fn name(&self) -> &str {
        self.program.rsplit(['/', '\\']).next().unwrap_or(&self.program)
    }

    /// What to show: the executable's name under its Owner (`Steam › steamwebhelper`), or its
    /// path where it has no Owner.
    pub fn label(&self) -> String {
        match &self.owner {
            Some(owner) => format!("{owner} › {}", self.name()),
            None => self.program.to_string(),
        }
    }
}

/// Traffic over a Span: per Program, and what the per-minute rollups summed beyond the Programs
/// and Destinations they keep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpanTraffic {
    /// The most first.
    pub programs: Vec<ProgramTraffic>,
    pub other: Bytes,
}

impl SpanTraffic {
    /// The Program that moved the most bytes, if any moved some.
    pub fn top(&self) -> Option<&ProgramTraffic> {
        self.programs.first().filter(|p| p.moved() > 0)
    }
}

/// Finds the Owner of an executable path, where it has one.
pub type Owners = Box<dyn Fn(&str) -> Option<Arc<str>> + Send + Sync>;

/// `flows` summed per Program and Destination, each Program with its Owner from `owner`, the
/// most first.
pub(crate) fn programs<'a>(flows: impl IntoIterator<Item = &'a Flow>, owner: impl Fn(&str) -> Option<Arc<str>>) -> Vec<ProgramTraffic> {
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut programs: Vec<(ProgramTraffic, HashMap<IpAddr, usize>)> = Vec::new();
    for f in flows {
        let i = *at.entry(&f.program).or_insert_with(|| {
            programs.push((
                ProgramTraffic {
                    program: f.program.clone(),
                    owner: None,
                    received: 0,
                    sent: 0,
                    destinations: Vec::new(),
                },
                HashMap::new(),
            ));
            programs.len() - 1
        });
        let (p, by_address) = &mut programs[i];
        p.received += f.received;
        p.sent += f.sent;
        let d = *by_address.entry(f.destination).or_insert_with(|| {
            p.destinations.push(DestinationTraffic {
                address: f.destination,
                received: 0,
                sent: 0,
            });
            p.destinations.len() - 1
        });
        p.destinations[d].received += f.received;
        p.destinations[d].sent += f.sent;
    }
    let mut programs: Vec<ProgramTraffic> = programs
        .into_iter()
        .map(|(mut p, _)| {
            p.destinations
                .sort_by(|a, b| b.moved().cmp(&a.moved()).then(a.address.cmp(&b.address)));
            p.owner = owner(&p.program);
            p
        })
        .collect();
    programs.sort_by(|a, b| b.moved().cmp(&a.moved()).then_with(|| a.program.cmp(&b.program)));
    programs
}

/// Each counted TCP socket's bytes at one reading, by inode: what the next reading counts from.
pub(crate) struct TcpCounters {
    /// The second it was read.
    pub(crate) time: i64,
    by_inode: HashMap<u64, TcpBytes>,
    /// The TCP sockets open then without a count (their family's dump failed): the next
    /// reading cannot tell what they moved since, so it counts nothing for them.
    uncounted: HashSet<u64>,
    /// The Programs named then, so the next reading shares their allocations.
    programs: HashSet<Arc<str>>,
}

/// The Traffic of `sockets`, read at second `now` with the process table `table`, against
/// `prev` (the previous reading's counters, `None` at a run's first): each socket's bytes
/// since `prev`, summed per Program its holder runs now and the Destination it reaches. A
/// socket that opened since counts all its bytes; one that closed counts none, so no rate ever
/// goes back. One that was open but uncounted at `prev` (its family's dump failed then) counts
/// nothing. A socket whose holder is unknown (another user's, or a Process that cannot be
/// read) counts for no one, and one to the machine itself (loopback, or its own address at
/// both ends) is no network traffic, as loopback is no interface. Unsupported when no socket
/// has a count, or at a run's first reading; returns the counters for the next reading as well.
pub(crate) fn traffic(
    now: i64,
    sockets: &[Socket],
    table: Option<&ProcessCountersTable>,
    prev: Option<&TcpCounters>,
) -> (Reading<Traffic>, Option<TcpCounters>) {
    let mut counters = TcpCounters {
        time: now,
        by_inode: sockets
            .iter()
            .filter(|s| s.inode != 0)
            .filter_map(|s| Some((s.inode, s.bytes?)))
            .collect(),
        uncounted: sockets
            .iter()
            .filter(|s| s.protocol == Protocol::Tcp && s.inode != 0 && s.bytes.is_none())
            .map(|s| s.inode)
            .collect(),
        programs: HashSet::new(),
    };
    if counters.by_inode.is_empty() {
        return (Reading::Unsupported, None);
    }
    let Some(prev) = prev.filter(|p| p.time < now) else {
        return (Reading::Unsupported, Some(counters));
    };
    let by_pid = holders(table);
    let mut flows: Vec<Flow> = Vec::new();
    let mut at: HashMap<(Arc<str>, IpAddr), usize> = HashMap::new();
    for s in sockets {
        let (SocketHolder::Pid(pid), Some(bytes)) = (s.holder, s.bytes) else {
            continue;
        };
        let remote = s.remote.ip().to_canonical();
        if remote.is_loopback() || remote == s.local.ip().to_canonical() {
            continue;
        }
        // A Process missing from the table ended between the two readings.
        let Some(&(_, name)) = by_pid.get(&pid) else { continue };
        let moved = match prev.by_inode.get(&s.inode) {
            Some(before) if bytes.received >= before.received && bytes.sent >= before.sent => TcpBytes {
                received: bytes.received - before.received,
                sent: bytes.sent - before.sent,
            },
            // Uncounted then: its bytes since are unknown, and all of them would be a spike.
            None if prev.uncounted.contains(&s.inode) => continue,
            // New since the previous reading, or a new socket under a reused inode.
            _ => bytes,
        };
        let program = share(&mut counters.programs, &prev.programs, s.program.as_ref().unwrap_or(name));
        let i = *at.entry((program.clone(), remote)).or_insert_with(|| {
            flows.push(Flow {
                program,
                destination: remote,
                received: 0,
                sent: 0,
            });
            flows.len() - 1
        });
        flows[i].received += moved.received;
        flows[i].sent += moved.sent;
    }
    flows.sort_by(most_first);
    let seconds = u32::try_from(now - prev.time).unwrap_or(u32::MAX);
    let traffic = Traffic {
        time: now,
        seconds,
        flows,
        complete: false,
    };
    (Reading::Value(traffic), Some(counters))
}

/// The allocation of Program `name`: the one this reading or the one before already has.
fn share(now: &mut HashSet<Arc<str>>, prev: &HashSet<Arc<str>>, name: &Arc<str>) -> Arc<str> {
    if let Some(p) = now.get(&**name) {
        return p.clone();
    }
    let p = prev.get(&**name).cloned().unwrap_or_else(|| name.clone());
    now.insert(p.clone());
    p
}

/// The live table and the kept part of a new traffic reading `now`: the Flows that moved
/// bytes, the top [`RETAINED`](super::RETAINED). Both are one `Arc` when nothing is left out.
pub(crate) fn keep_traffic(now: Traffic) -> (Arc<Traffic>, Arc<Traffic>) {
    let moving = now.flows.iter().take_while(|f| f.moved() > 0).count().min(super::RETAINED);
    if moving == now.flows.len() {
        let all = Arc::new(now);
        return (all.clone(), all);
    }
    let kept = Arc::new(Traffic {
        time: now.time,
        seconds: now.seconds,
        flows: now.flows[..moving].to_vec(),
        complete: now.complete,
    });
    (Arc::new(now), kept)
}

/// The traffic tables read from `from` to `to` (inclusive), each once: consecutive seconds
/// share one until the next reading, and a table read before `from` is not counted again.
pub(crate) fn tables_read(timeline: &Timeline<Sample>, from: i64, to: i64) -> Vec<Arc<Traffic>> {
    let mut tables: Vec<Arc<Traffic>> = Vec::new();
    for (_, sample) in timeline.range(from, to) {
        if let Reading::Value(table) = &sample.traffic
            && (from..=to).contains(&table.time)
            && tables.last().is_none_or(|l| !Arc::ptr_eq(l, table))
        {
            tables.push(table.clone());
        }
    }
    tables
}

/// The tables of a minute summed per Program and Destination: the `keep` that moved the most,
/// and what the rest moved; `None` when there are no tables.
pub(crate) fn roll_up(tables: &[Arc<Traffic>], keep: usize) -> Option<(Vec<Flow>, Bytes)> {
    if tables.is_empty() {
        return None;
    }
    let mut at: HashMap<(&str, IpAddr), usize> = HashMap::new();
    let mut flows: Vec<Flow> = Vec::new();
    for f in tables.iter().flat_map(|t| &t.flows) {
        let i = *at.entry((&f.program, f.destination)).or_insert_with(|| {
            flows.push(Flow {
                received: 0,
                sent: 0,
                ..f.clone()
            });
            flows.len() - 1
        });
        flows[i].received += f.received;
        flows[i].sent += f.sent;
    }
    flows.sort_by(most_first);
    let rest = flows.split_off(keep.min(flows.len()));
    let other = rest.iter().fold(Bytes::default(), |o, f| Bytes {
        received: o.received + f.received,
        sent: o.sent + f.sent,
    });
    Some((flows, other))
}

/// The order of traffic tables: the most bytes first, then by Program and Destination.
pub(crate) fn most_first(a: &Flow, b: &Flow) -> std::cmp::Ordering {
    b.moved()
        .cmp(&a.moved())
        .then_with(|| a.program.cmp(&b.program))
        .then(a.destination.cmp(&b.destination))
}
