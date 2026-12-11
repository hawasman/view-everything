//! What the helper reports and how (ADR-0020): from snapshots of every process's cumulative
//! byte counts per protocol and remote address, the bytes moved since the snapshot before,
//! written to stdout as NUL-terminated records:
//!
//! - `!ready` once counting;
//! - `flow\t<pid>\t<tcp|udp>\t<address>\t<received>\t<sent>\t<program>` for each process and
//!   remote address that moved bytes since the last round, its Program (executable path, or
//!   process name where that cannot be read) last, as it may hold tabs.
//!
//! Loopback is no network traffic and is left out, as the engine leaves it out.

use std::collections::HashMap;
use std::io::{self, Write};
use std::net::IpAddr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    Tcp,
    Udp,
}

impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Protocol::Tcp => "tcp",
            Protocol::Udp => "udp",
        }
    }

    pub fn parse(text: &str) -> Option<Protocol> {
        match text {
            "tcp" => Some(Protocol::Tcp),
            "udp" => Some(Protocol::Udp),
            _ => None,
        }
    }
}

/// One process's traffic with one remote address over one protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub pid: u32,
    pub protocol: Protocol,
    pub address: IpAddr,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub received: u64,
    pub sent: u64,
}

/// The counts of the previous snapshot, which the next is told against.
#[derive(Default)]
pub struct Tracker {
    last: HashMap<Key, Counts>,
}

impl Tracker {
    /// What moved since the previous snapshot, by key; keys that moved nothing are left out.
    /// A key new since then counts all of its bytes; one whose count went back was removed and
    /// counted again from zero (its process ended and the PID was reused), so it counts all of
    /// them too. Keys gone since are forgotten.
    pub fn moved(&mut self, snapshot: impl IntoIterator<Item = (Key, Counts)>) -> Vec<(Key, Counts)> {
        let mut now: HashMap<Key, Counts> = HashMap::new();
        let mut moved = Vec::new();
        for (key, counts) in snapshot {
            if key.address.to_canonical().is_loopback() {
                continue;
            }
            let before = self
                .last
                .get(&key)
                .copied()
                .filter(|b| b.received <= counts.received && b.sent <= counts.sent)
                .unwrap_or_default();
            let delta = Counts {
                received: counts.received - before.received,
                sent: counts.sent - before.sent,
            };
            if delta != Counts::default() {
                moved.push((key, delta));
            }
            now.insert(key, counts);
        }
        self.last = now;
        moved
    }
}

/// Writes the `!ready` record.
pub fn write_ready(out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"!ready\0")?;
    out.flush()
}

/// Writes one `flow` record for each of `moved`, its Program from `program` (by PID), then
/// flushes. A Program with a NUL cannot be said and is written without it.
pub fn write_moved(out: &mut impl Write, moved: &[(Key, Counts)], mut program: impl FnMut(u32) -> String) -> io::Result<()> {
    let mut programs: HashMap<u32, String> = HashMap::new();
    for (key, counts) in moved {
        let program = programs.entry(key.pid).or_insert_with(|| program(key.pid).replace('\0', ""));
        write!(
            out,
            "flow\t{}\t{}\t{}\t{}\t{}\t{}\0",
            key.pid,
            key.protocol.name(),
            key.address.to_canonical(),
            counts.received,
            counts.sent,
            program
        )?;
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(pid: u32, protocol: Protocol, address: &str) -> Key {
        Key {
            pid,
            protocol,
            address: address.parse().unwrap(),
        }
    }

    fn counts(received: u64, sent: u64) -> Counts {
        Counts { received, sent }
    }

    #[test]
    fn each_round_reports_what_moved_since_the_last_and_leaves_loopback_out() {
        let mut tracker = Tracker::default();
        let dns = key(300, Protocol::Udp, "1.1.1.1");
        let web = key(400, Protocol::Tcp, "2606:4700::1111");
        let local = key(400, Protocol::Tcp, "::ffff:127.0.0.1");
        assert_eq!(
            tracker.moved([(dns, counts(0, 64)), (web, counts(1_000, 100)), (local, counts(9, 9))]),
            vec![(dns, counts(0, 64)), (web, counts(1_000, 100))]
        );
        // web moved nothing; dns 128 more out and an answer in.
        assert_eq!(
            tracker.moved([(dns, counts(200, 192)), (web, counts(1_000, 100))]),
            vec![(dns, counts(200, 128))]
        );
        // The PID was reused: its count started again from zero.
        assert_eq!(tracker.moved([(dns, counts(10, 0))]), vec![(dns, counts(10, 0))]);
    }

    #[test]
    fn records_are_nul_terminated_with_the_program_last() {
        let mut out = Vec::new();
        let moved = [
            (key(300, Protocol::Udp, "1.1.1.1"), counts(200, 128)),
            (key(300, Protocol::Udp, "::ffff:8.8.8.8"), counts(0, 64)),
        ];
        write_moved(&mut out, &moved, |pid| format!("/usr/lib/a\tb {pid}")).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "flow\t300\tudp\t1.1.1.1\t200\t128\t/usr/lib/a\tb 300\0flow\t300\tudp\t8.8.8.8\t0\t64\t/usr/lib/a\tb 300\0"
        );
    }
}
