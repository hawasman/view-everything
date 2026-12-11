//! Counting with eBPF: loads `bpf/nettrace.bpf.o` (see `bpf/nettrace.bpf.c`), attaches it to
//! the kernel's TCP and UDP send and receive functions, and once a second reads the map it
//! counts in, reporting what moved since (see [`crate::record`]).

use crate::record::{self, Counts, Key, Protocol, Tracker};
use aya::maps::HashMap as BpfMap;
use aya::programs::{FEntry, FExit};
use aya::{Btf, Ebpf, EbpfLoader, Pod};
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::thread;
use std::time::Duration;

/// The compiled programs, built by `bpf/build.sh` and committed (ADR-0020).
static OBJECT: &[u8] = aya::include_bytes_aligned!("../bpf/nettrace.bpf.o");

/// The programs that count, and the kernel functions they attach to. `udpv6_sendmsg` is absent
/// where IPv6 is not built in and not loaded: then IPv6 UDP sends go uncounted.
const FENTRIES: [(&str, &str, bool); 4] = [
    ("ve_tcp_sendmsg", "tcp_sendmsg", true),
    ("ve_udp_sendmsg", "udp_sendmsg", true),
    ("ve_udpv6_sendmsg", "udpv6_sendmsg", false),
    ("ve_skb_consume_udp", "skb_consume_udp", true),
];

/// The map's key and value, laid out as `struct key` and `struct counts` in the C program.
#[repr(C)]
#[derive(Clone, Copy)]
struct RawKey {
    pid: u32,
    protocol: u8,
    family: u8,
    pad: u16,
    addr: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawCounts {
    received: u64,
    sent: u64,
}

// SAFETY: plain `repr(C)` integers and arrays, with no padding beyond `pad`, valid for any bytes.
unsafe impl Pod for RawKey {}
// SAFETY: as above.
unsafe impl Pod for RawCounts {}

const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;

pub fn run() -> i32 {
    // SAFETY: prctl with these options takes no pointers. No new privileges for anything this
    // process starts; and if pkexec (its parent) dies, it ends too.
    unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    }
    let btf = match Btf::from_sys_fs() {
        Ok(btf) => btf,
        Err(e) => {
            eprintln!("ve-nettrace: this kernel has no BTF ({e}); it needs Linux 5.8 or later with BTF");
            return crate::EXIT_NO_EBPF;
        }
    };
    let mut ebpf = match EbpfLoader::new().btf(Some(&btf)).load(OBJECT) {
        Ok(ebpf) => ebpf,
        Err(e) => {
            eprintln!("ve-nettrace: could not load the eBPF programs: {e}");
            return crate::EXIT_NO_EBPF;
        }
    };
    if let Err(e) = attach(&mut ebpf, &btf) {
        eprintln!("ve-nettrace: {e}");
        return crate::EXIT_NOT_ATTACHED;
    }
    let Some(map) = ebpf.map_mut("COUNTS") else {
        eprintln!("ve-nettrace: the eBPF object has no COUNTS map");
        return crate::EXIT_NO_EBPF;
    };
    let mut map: BpfMap<_, RawKey, RawCounts> = match BpfMap::try_from(map) {
        Ok(map) => map,
        Err(e) => {
            eprintln!("ve-nettrace: {e}");
            return crate::EXIT_NO_EBPF;
        }
    };
    let mut out = io::stdout().lock();
    if record::write_ready(&mut out).is_err() {
        return 0;
    }
    let mut tracker = Tracker::default();
    loop {
        thread::sleep(Duration::from_secs(1));
        let mut ended: Vec<RawKey> = Vec::new();
        let mut snapshot: Vec<(Key, Counts)> = Vec::new();
        for (raw, counts) in map.iter().flatten() {
            if !Path::new(&format!("/proc/{}", raw.pid)).exists() {
                ended.push(raw);
            }
            if let Some(key) = key(&raw) {
                snapshot.push((
                    key,
                    Counts {
                        received: counts.received,
                        sent: counts.sent,
                    },
                ));
            }
        }
        // Counted already: what a process that ended moved since the last round is reported
        // now, and its keys are dropped so the map does not fill.
        let moved = tracker.moved(snapshot);
        if record::write_moved(&mut out, &moved, program).is_err() {
            return 0;
        }
        for raw in ended {
            let _ = map.remove(&raw);
        }
    }
}

/// Loads and attaches each program; the receive one for this kernel's `tcp_recvmsg`.
fn attach(ebpf: &mut Ebpf, btf: &Btf) -> Result<(), String> {
    for (name, function, required) in FENTRIES {
        let program: &mut FEntry = ebpf
            .program_mut(name)
            .ok_or_else(|| format!("the eBPF object has no {name}"))?
            .try_into()
            .map_err(|e| format!("{name}: {e}"))?;
        let attached = program
            .load(function, btf)
            .map_err(|e| e.to_string())
            .and_then(|()| program.attach().map(|_| ()).map_err(|e| e.to_string()));
        match attached {
            Ok(()) => {}
            Err(e) if required => return Err(format!("could not attach to {function}: {e}")),
            Err(e) => eprintln!("ve-nettrace: {function} not counted: {e}"),
        }
    }
    // tcp_recvmsg lost its `nonblock` argument in Linux 5.19, which moves its return value.
    let name = if kernel_at_least(5, 19) {
        "ve_tcp_recvmsg5"
    } else {
        "ve_tcp_recvmsg6"
    };
    let program: &mut FExit = ebpf
        .program_mut(name)
        .ok_or_else(|| format!("the eBPF object has no {name}"))?
        .try_into()
        .map_err(|e| format!("{name}: {e}"))?;
    program
        .load("tcp_recvmsg", btf)
        .map_err(|e| format!("could not attach to tcp_recvmsg: {e}"))?;
    program.attach().map_err(|e| format!("could not attach to tcp_recvmsg: {e}"))?;
    Ok(())
}

/// The key a map entry stands for; `None` for one of a protocol or family it never writes.
fn key(raw: &RawKey) -> Option<Key> {
    let protocol = match raw.protocol {
        6 => Protocol::Tcp,
        17 => Protocol::Udp,
        _ => return None,
    };
    let address = match raw.family {
        AF_INET => IpAddr::V4(Ipv4Addr::new(raw.addr[0], raw.addr[1], raw.addr[2], raw.addr[3])),
        AF_INET6 => IpAddr::V6(Ipv6Addr::from(raw.addr)),
        _ => return None,
    };
    Some(Key {
        pid: raw.pid,
        protocol,
        address,
    })
}

/// The Program process `pid` runs: its executable's path, or its name where that cannot be
/// read (a process that just ended).
fn program(pid: u32) -> String {
    if let Ok(target) = fs::read_link(format!("/proc/{pid}/exe"))
        && let Some(path) = target.to_str()
    {
        return path.strip_suffix(" (deleted)").unwrap_or(path).to_owned();
    }
    fs::read_to_string(format!("/proc/{pid}/comm")).map_or_else(|_| pid.to_string(), |name| name.trim_end().to_owned())
}

/// Whether the running kernel is at least `major.minor`.
fn kernel_at_least(major: u32, minor: u32) -> bool {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let mut parts = release.trim().split(['.', '-']).map(|p| p.parse::<u32>().unwrap_or(0));
    let version = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    version >= (major, minor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_key_reads_as_the_protocol_and_remote_address() {
        let mut addr = [0u8; 16];
        addr[..4].copy_from_slice(&[93, 184, 216, 34]);
        let raw = RawKey {
            pid: 7,
            protocol: 17,
            family: AF_INET,
            pad: 0,
            addr,
        };
        assert_eq!(
            key(&raw),
            Some(Key {
                pid: 7,
                protocol: Protocol::Udp,
                address: "93.184.216.34".parse().unwrap()
            })
        );
        assert_eq!(key(&RawKey { protocol: 1, ..raw }), None);
    }

    #[test]
    fn the_object_holds_every_program_and_the_map() {
        let object = aya_obj::Object::parse(OBJECT).expect("a valid eBPF object");
        let mut names: Vec<&str> = object.programs.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "ve_skb_consume_udp",
                "ve_tcp_recvmsg5",
                "ve_tcp_recvmsg6",
                "ve_tcp_sendmsg",
                "ve_udp_sendmsg",
                "ve_udpv6_sendmsg"
            ]
        );
        assert!(object.maps.contains_key("COUNTS"));
        assert_eq!(object.license.to_str(), Ok("Dual MIT/GPL"));
        assert_eq!(size_of::<RawKey>(), 24);
        assert_eq!(size_of::<RawCounts>(), 16);
    }
}
