//! Traffic per Program and Destination through the `Net` handle (#71, #72, #128): each
//! socket's kernel byte counts, read with the connections every two seconds, summed per Program
//! its holder runs and Destination it reaches, and kept on the Performance Timeline and in its
//! per-minute rollups.

use std::collections::VecDeque;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ve_core::CategoryMap;
use ve_engine::net::{Net, ProgramTraffic, Protocol, RETAINED, Socket, SocketHolder, State, TcpBytes, Traffic};
use ve_engine::perf::{Backend, Counters, Perf, ProcessCounters, ProcessCountersTable, ProcessId, Reading};
use ve_engine::timeline::Moment;
use ve_engine::{Config, Engine};
use ve_scan::VolumeInfo;

/// A TCP socket `inode` held by `holder` to 10.0.0.9:443, its cumulative bytes received and
/// sent; its Program is the holder's process name (its executable unread).
fn tcp(inode: u64, holder: SocketHolder, received: u64, sent: u64) -> Socket {
    Socket {
        protocol: Protocol::Tcp,
        local: SocketAddr::from(([10, 0, 0, 2], 40_000 + (inode % 20_000) as u16)),
        remote: SocketAddr::from(([10, 0, 0, 9], 443)),
        state: State::Established,
        holder,
        inode,
        bytes: Some(TcpBytes { received, sent }),
        program: None,
    }
}

/// `socket` with its holder running executable `exe`.
fn running(mut socket: Socket, exe: &str) -> Socket {
    socket.program = Some(exe.into());
    socket
}

/// `socket` to `remote`.
fn to(mut socket: Socket, remote: &str) -> Socket {
    socket.remote = remote.parse().unwrap();
    socket
}

fn pid(pid: u32) -> SocketHolder {
    SocketHolder::Pid(pid)
}

fn no_counters() -> Counters {
    Counters {
        cpu: Reading::Unsupported,
        core_kinds: Arc::from([]),
        memory: Reading::Unsupported,
        disks: Reading::Unsupported,
        network: Reading::Unsupported,
    }
}

fn table(processes: &[(u32, &'static str)]) -> Reading<ProcessCountersTable> {
    Reading::Value(ProcessCountersTable {
        processes: processes
            .iter()
            .map(|&(pid, name)| ProcessCounters {
                id: id(pid),
                ppid: 1,
                name: name.into(),
                cpu_ticks: 0,
                rss: None,
                io: None,
            })
            .collect(),
        boot_time: None,
        ticks_per_second: 100,
    })
}

/// A backend whose readings of the sockets are `readings`, one per reading (the last repeats),
/// and whose process table is `processes` (PID and name; each started at tick PID).
struct Scripted {
    readings: VecDeque<Vec<Socket>>,
    processes: Vec<(u32, &'static str)>,
}

impl Backend for Scripted {
    fn read(&mut self) -> Counters {
        no_counters()
    }

    fn processes(&mut self, _: bool) -> Reading<ProcessCountersTable> {
        table(&self.processes)
    }

    fn connections(&mut self) -> Reading<Vec<Socket>> {
        let reading = if self.readings.len() > 1 {
            self.readings.pop_front().unwrap()
        } else {
            self.readings[0].clone()
        };
        Reading::Value(reading)
    }
}

fn id(pid: u32) -> ProcessId {
    ProcessId {
        pid,
        start: u64::from(pid),
    }
}

fn scripted(processes: Vec<(u32, &'static str)>, readings: Vec<Vec<Socket>>) -> Box<Scripted> {
    Box::new(Scripted {
        readings: readings.into(),
        processes,
    })
}

/// A recorder over `readings`. Connections are read at the first two ticks, then every two
/// seconds: ticks 100, 101, 103, 105, ... take readings 0, 1, 2, 3, ...
fn recorder(processes: Vec<(u32, &'static str)>, readings: Vec<Vec<Socket>>) -> (Perf, Net) {
    let perf = Perf::manual(scripted(processes, readings), Arc::new(|| {}));
    let net = Net::new(&perf);
    (perf, net)
}

fn traffic(net: &Net, moment: Moment) -> Arc<Traffic> {
    net.at(moment).expect("a sample").traffic.value().expect("traffic").clone()
}

/// Each Program, bytes received and bytes sent, the most first.
fn rows(net: &Net, traffic: &Traffic) -> Vec<(String, u64, u64)> {
    totals(&net.programs(traffic))
}

fn totals(programs: &[ProgramTraffic]) -> Vec<(String, u64, u64)> {
    programs.iter().map(|p| (p.program.to_string(), p.received, p.sent)).collect()
}

fn row(program: &str, received: u64, sent: u64) -> (String, u64, u64) {
    (program.to_owned(), received, sent)
}

#[test]
fn a_programs_rates_sum_its_sockets_and_a_closed_socket_never_goes_back() {
    let (perf, net) = recorder(
        vec![(10, "firefox"), (20, "curl")],
        vec![
            vec![tcp(1, pid(10), 1_000, 100), tcp(2, pid(10), 0, 0), tcp(3, pid(20), 50_000, 50_000)],
            // curl's socket closed and a new one opened.
            vec![tcp(1, pid(10), 3_000, 300), tcp(2, pid(10), 400, 0), tcp(4, pid(20), 10, 0)],
            vec![tcp(1, pid(10), 5_000, 300), tcp(4, pid(20), 10, 0)],
        ],
    );
    for t in [100, 101, 102, 103] {
        perf.tick(t);
    }

    // What each moved from the reading at 100 to the one at 101: both of firefox's sockets,
    // all of curl's new one and nothing of its closed one.
    let at_101 = traffic(&net, Moment::At(101));
    assert_eq!(at_101.seconds, 1);
    assert_eq!(rows(&net, &at_101), vec![row("firefox", 2_400, 200), row("curl", 10, 0)]);
    // Shown until the next reading.
    assert!(Arc::ptr_eq(&at_101, &traffic(&net, Moment::At(102))));

    // From 101 to 103: two seconds, firefox received 2 000 bytes.
    let live = traffic(&net, Moment::Live);
    assert_eq!(rows(&net, &live), vec![row("firefox", 2_000, 0), row("curl", 0, 0)]);
    let firefox = &net.programs(&live)[0];
    assert_eq!((live.rate(firefox.received), live.rate(firefox.sent)), (1_000, 0));
}

#[test]
fn every_process_of_one_executable_counts_as_one_program_per_destination() {
    let firefox = "/usr/lib/firefox/firefox";
    let (perf, net) = recorder(
        // Three Processes of one executable, and one of another.
        vec![(10, "firefox"), (11, "Web Content"), (12, "Socket Process"), (20, "curl")],
        vec![
            vec![
                running(tcp(1, pid(10), 0, 0), firefox),
                running(to(tcp(2, pid(11), 0, 0), "93.184.216.34:443"), firefox),
                running(to(tcp(3, pid(12), 0, 0), "93.184.216.34:80"), firefox),
                running(tcp(4, pid(20), 0, 0), "/usr/bin/curl"),
            ],
            vec![
                running(tcp(1, pid(10), 100, 10), firefox),
                running(to(tcp(2, pid(11), 2_000, 20), "93.184.216.34:443"), firefox),
                running(to(tcp(3, pid(12), 300, 30), "93.184.216.34:80"), firefox),
                running(tcp(4, pid(20), 50, 5), "/usr/bin/curl"),
            ],
        ],
    );
    for t in [100, 101] {
        perf.tick(t);
    }
    let programs = net.programs(&traffic(&net, Moment::Live));
    assert_eq!(totals(&programs), vec![row(firefox, 2_400, 60), row("/usr/bin/curl", 50, 5)]);
    // One Destination per address, whatever the port.
    let destinations: Vec<(IpAddr, u64, u64)> = programs[0].destinations.iter().map(|d| (d.address, d.received, d.sent)).collect();
    assert_eq!(
        destinations,
        vec![
            ("93.184.216.34".parse().unwrap(), 2_300, 50),
            ("10.0.0.9".parse().unwrap(), 100, 10)
        ]
    );
    assert_eq!(programs[0].name(), "firefox");
}

#[test]
fn a_program_shows_under_the_owner_of_its_executable_where_it_has_one() {
    let perf = Perf::manual(
        scripted(
            vec![(10, "game"), (20, "curl")],
            vec![
                vec![
                    running(tcp(1, pid(10), 0, 0), "/opt/Game/bin/game"),
                    running(tcp(2, pid(20), 0, 0), "/usr/local/bin/curl"),
                ],
                vec![
                    running(tcp(1, pid(10), 900, 9), "/opt/Game/bin/game"),
                    running(tcp(2, pid(20), 50, 5), "/usr/local/bin/curl"),
                ],
            ],
        ),
        Arc::new(|| {}),
    );
    let net = Net::with_owners(
        &perf,
        Some(Box::new(|exe: &str| exe.starts_with("/opt/Game/").then(|| "Game".into()))),
    );
    for t in [100, 101] {
        perf.tick(t);
    }
    let programs = net.programs(&traffic(&net, Moment::Live));
    let shown: Vec<(Option<&str>, String)> = programs.iter().map(|p| (p.owner.as_deref(), p.label())).collect();
    assert_eq!(
        shown,
        vec![(Some("Game"), "Game › game".to_owned()), (None, "/usr/local/bin/curl".to_owned())]
    );
}

#[test]
fn a_socket_that_moves_to_another_process_counts_for_its_program_from_then() {
    let (perf, net) = recorder(
        vec![(10, "server"), (11, "worker")],
        vec![
            vec![running(tcp(7, pid(10), 1_000, 1_000), "/usr/bin/server")],
            vec![running(tcp(7, pid(10), 1_500, 1_000), "/usr/bin/server")],
            // Handed over: the worker holds it now and moved 600 more bytes on it.
            vec![running(tcp(7, pid(11), 2_100, 1_000), "/usr/bin/worker")],
        ],
    );
    for t in [100, 101, 102, 103] {
        perf.tick(t);
    }
    assert_eq!(
        rows(&net, &traffic(&net, Moment::Live)),
        vec![row("/usr/bin/worker", 600, 0)],
        "the server holds no socket now"
    );
    // What the server moved while it held the socket stays its own.
    let span = net.traffic(0, 200).expect("traffic");
    assert_eq!(
        totals(&span.programs),
        vec![row("/usr/bin/worker", 600, 0), row("/usr/bin/server", 500, 0)]
    );
}

#[test]
fn a_socket_of_an_unreadable_process_counts_for_no_one() {
    let (perf, net) = recorder(
        vec![(10, "firefox")],
        vec![
            vec![tcp(1, SocketHolder::Unknown, 0, 0), tcp(2, pid(10), 0, 0), tcp(3, pid(99), 0, 0)],
            // 99 has ended: it is not in the process table read with the sockets.
            vec![
                tcp(1, SocketHolder::Unknown, 9_000, 9_000),
                tcp(2, pid(10), 500, 5),
                tcp(3, pid(99), 7, 7),
            ],
        ],
    );
    for t in [100, 101] {
        perf.tick(t);
    }
    assert_eq!(rows(&net, &traffic(&net, Moment::Live)), vec![row("firefox", 500, 5)]);
}

#[test]
fn a_socket_uncounted_at_the_previous_reading_is_no_spike() {
    let mut uncounted = tcp(2, pid(10), 0, 0);
    uncounted.bytes = None;
    let (perf, net) = recorder(
        vec![(10, "firefox")],
        vec![
            vec![tcp(1, pid(10), 0, 0), uncounted],
            // Its family's dump failed at the reading before: what it moved since is unknown.
            vec![tcp(1, pid(10), 100, 10), tcp(2, pid(10), 9_000_000, 9_000_000)],
            vec![tcp(1, pid(10), 200, 20), tcp(2, pid(10), 9_000_500, 9_000_000)],
        ],
    );
    for t in [100, 101] {
        perf.tick(t);
    }
    assert_eq!(rows(&net, &traffic(&net, Moment::Live)), vec![row("firefox", 100, 10)]);
    for t in [102, 103] {
        perf.tick(t);
    }
    assert_eq!(rows(&net, &traffic(&net, Moment::Live)), vec![row("firefox", 600, 10)]);
}

#[test]
fn no_socket_counts_are_unsupported_not_zero() {
    let mut uncounted = tcp(1, pid(10), 0, 0);
    uncounted.bytes = None;
    let (perf, net) = recorder(vec![(10, "firefox")], vec![vec![uncounted]]);
    for t in [100, 101, 102, 103] {
        perf.tick(t);
    }
    assert_eq!(net.live().unwrap().traffic, Reading::Unsupported);
    assert_eq!(net.at(Moment::At(103)).unwrap().traffic, Reading::Unsupported);
    assert_eq!(net.traffic(0, 200), None);
    assert_eq!(net.summary(0, 200).top_program(), None);
}

#[test]
fn a_sample_keeps_the_flows_that_moved_the_most_and_live_lists_every_one() {
    // 230 Programs, the higher the PID the more bytes, and one idle.
    let mut processes: Vec<(u32, &'static str)> = (1..=230).map(|p| (p, "busy")).collect();
    processes.push((1_000, "idle"));
    let reading = |scale: u64| -> Vec<Socket> {
        let mut sockets: Vec<Socket> = (1..=230u32)
            .map(|p| running(tcp(u64::from(p), pid(p), u64::from(p) * scale, 0), &format!("/bin/p{p:03}")))
            .collect();
        sockets.push(tcp(5_000, pid(1_000), 0, 0));
        sockets
    };
    let (perf, net) = recorder(processes, vec![reading(0), reading(10)]);
    for t in [100, 101] {
        perf.tick(t);
    }

    let live = traffic(&net, Moment::Live);
    assert_eq!(live.flows.len(), 231, "the live view is not capped");
    let kept = traffic(&net, Moment::At(101));
    assert_eq!(kept.flows.len(), RETAINED);
    assert_eq!(kept.flows.first().map(|f| &*f.program), Some("/bin/p230"));
    assert_eq!(kept.flows.last().map(|f| &*f.program), Some("/bin/p031"), "the top by bytes");
}

#[test]
fn the_stretch_names_the_program_that_moved_the_most_bytes() {
    let (perf, net) = recorder(
        vec![(10, "firefox"), (20, "rsync")],
        vec![
            vec![tcp(1, pid(10), 0, 0), tcp(2, pid(20), 0, 0)],
            // firefox bursts once; rsync moves steadily and moves more over the stretch.
            vec![tcp(1, pid(10), 5_000, 0), tcp(2, pid(20), 0, 2_000)],
            vec![tcp(1, pid(10), 5_000, 0), tcp(2, pid(20), 0, 4_000)],
            vec![tcp(1, pid(10), 5_000, 0), tcp(2, pid(20), 0, 6_000)],
        ],
    );
    for t in 100..=105 {
        perf.tick(t);
    }

    let span = net.traffic(0, 200).expect("traffic");
    assert_eq!(totals(&span.programs), vec![row("rsync", 0, 6_000), row("firefox", 5_000, 0)]);
    assert_eq!(net.summary(0, 200).top_program().map(|p| &*p.program), Some("rsync"));
    // Up to 102, only firefox's burst and rsync's first 2 000 bytes were read.
    assert_eq!(net.summary(0, 102).top_program().map(|p| &*p.program), Some("firefox"));
    // From 102 on, the table read at 101 and shown at 102 is not counted again; a kept table
    // holds only the Flows that moved bytes.
    assert_eq!(totals(&net.traffic(102, 200).unwrap().programs), vec![row("rsync", 0, 4_000)]);
    // A past Moment shows that second's traffic.
    assert_eq!(
        rows(&net, &traffic(&net, Moment::At(104))),
        vec![row("rsync", 0, 2_000)],
        "a sample keeps the Flows that moved bytes"
    );
}

#[test]
fn a_connection_to_the_machine_itself_is_no_network_traffic() {
    let (perf, net) = recorder(
        vec![(10, "firefox"), (20, "steam")],
        vec![
            vec![
                tcp(1, pid(10), 0, 0),
                to(tcp(2, pid(20), 0, 0), "127.0.0.1:4000"),
                to(tcp(3, pid(20), 0, 0), "[::ffff:127.0.0.1]:4000"),
                // Its own LAN address at both ends: routed over loopback too.
                to(tcp(4, pid(20), 0, 0), "10.0.0.2:4000"),
            ],
            vec![
                tcp(1, pid(10), 300, 30),
                to(tcp(2, pid(20), 9_000, 9_000), "127.0.0.1:4000"),
                to(tcp(3, pid(20), 9_000, 9_000), "[::ffff:127.0.0.1]:4000"),
                to(tcp(4, pid(20), 9_000, 9_000), "10.0.0.2:4000"),
            ],
        ],
    );
    for t in [100, 101] {
        perf.tick(t);
    }
    assert_eq!(rows(&net, &traffic(&net, Moment::Live)), vec![row("firefox", 300, 30)]);
}

/// rsync talking to 22 Destinations, 203.0.113.1 to .22: at its `k`th reading, Destination
/// `i` has received `100 k i` bytes and sent `10 k i`.
struct Counting {
    readings: u64,
}

impl Backend for Counting {
    fn read(&mut self) -> Counters {
        no_counters()
    }

    fn processes(&mut self, _: bool) -> Reading<ProcessCountersTable> {
        table(&[(10, "rsync")])
    }

    fn connections(&mut self) -> Reading<Vec<Socket>> {
        let k = self.readings;
        self.readings += 1;
        Reading::Value(
            (1..=22u64)
                .map(|i| {
                    let socket = running(tcp(i, pid(10), 100 * k * i, 10 * k * i), "/usr/bin/rsync");
                    to(socket, &format!("203.0.113.{i}:873"))
                })
                .collect(),
        )
    }
}

fn config(data: &Path, mounted: Vec<VolumeInfo>) -> Config {
    Config {
        index_path: Some(data.join("index.bin")),
        volumes: mounted.clone(),
        mounted,
        remotes: Vec::new(),
        intervals: Default::default(),
        categories: CategoryMap::builtin(),
        live_helper: false,
    }
}

#[test]
fn totals_for_a_span_read_the_per_minute_rollups_once_its_seconds_are_gone() {
    let data = tempfile::tempdir().unwrap();
    let engine = Engine::start_with_perf(config(data.path(), Vec::new()), Arc::new(|| {}), Box::new(Counting { readings: 0 }));
    // Three minutes: readings at 6000, 6001, 6003, ..., 6179, the 0th to the 90th.
    for t in 6000..=6179 {
        engine.perf.tick(t);
    }
    let from_seconds = engine.net.traffic(6000, 6179).expect("traffic");
    // An hour later its seconds have expired; the third minute is rolled up then.
    engine.perf.tick(6179 + 3700);
    assert_eq!(engine.perf.count(6000, 6179), 0, "the seconds are gone");

    let span = engine.net.traffic(6000, 6179).expect("traffic from the rollups");
    let rsync = &span.programs[0];
    // Each Destination `i` moved 9 000 i bytes in and 900 i out; each rollup keeps the top 20,
    // so .1 and .2 are what the minutes summed as other.
    assert_eq!((&*rsync.program, rsync.destinations.len()), ("/usr/bin/rsync", 20));
    assert_eq!((rsync.received, rsync.sent), (9_000 * 250, 900 * 250));
    assert_eq!((span.other.received, span.other.sent), (9_000 * 3, 900 * 3));
    assert_eq!(
        rsync.received + span.other.received,
        from_seconds.programs[0].received + from_seconds.other.received,
        "the same bytes as before the seconds expired"
    );
    engine.shutdown();
}

#[test]
fn an_indexed_executable_shows_under_its_owner_through_the_engine() {
    let (data, fixture) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::create_dir_all(fixture.path().join("proj/target")).unwrap();
    fs::write(fixture.path().join("proj/Cargo.toml"), "[package]").unwrap();
    fs::write(fixture.path().join("proj/target/tool"), "x").unwrap();
    let tool = fixture.path().join("proj/target/tool");
    let volume = VolumeInfo {
        mount: fixture.path().to_path_buf(),
        identity: "uuid:fixture".into(),
        fs_type: "ext4".into(),
        label: "fixture".into(),
        removable: false,
        network: false,
        read_only: false,
    };
    let backend = scripted(
        vec![(10, "tool"), (20, "curl")],
        vec![
            vec![
                running(tcp(1, pid(10), 0, 0), tool.to_str().unwrap()),
                running(tcp(2, pid(20), 0, 0), "/nowhere/curl"),
            ],
            vec![
                running(tcp(1, pid(10), 800, 8), tool.to_str().unwrap()),
                running(tcp(2, pid(20), 40, 4), "/nowhere/curl"),
            ],
        ],
    );
    let engine = Engine::start_with_perf(config(data.path(), vec![volume]), Arc::new(|| {}), backend);
    let deadline = Instant::now() + Duration::from_secs(10);
    while engine
        .shared
        .index
        .read()
        .find_path(&tool)
        .and_then(|id| engine.shared.index.read().entry_owner(id).cloned())
        .is_none()
    {
        assert!(Instant::now() < deadline, "timed out waiting for the Owners");
        std::thread::sleep(Duration::from_millis(20));
    }
    for t in [100, 101] {
        engine.perf.tick(t);
    }
    let programs = engine.net.programs(&traffic(&engine.net, Moment::Live));
    let owners: Vec<(&str, Option<&str>)> = programs.iter().map(|p| (p.name(), p.owner.as_deref())).collect();
    assert_eq!(owners, vec![("tool", Some("proj")), ("curl", None)]);
    engine.shutdown();
}

#[test]
fn a_rollup_written_before_traffic_per_program_still_loads() {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write as _;
    let dir = tempfile::tempdir().unwrap();
    // A rollup as ADR-0019's first version wrote it: traffic per Process.
    let old = r#"{"time":6000,"seconds":60,"cpu":0.3,"cpu_peak":0.5,"memory":0.4,"disk_read":null,"disk_write":null,"received":10,"sent":20,"processes":[],"traffic":[{"id":{"pid":7,"start":1},"name":"rsync","received":5,"sent":6}]}"#;
    let mut member = GzEncoder::new(Vec::new(), Compression::default());
    member.write_all(old.as_bytes()).unwrap();
    member.write_all(b"\n").unwrap();
    fs::write(dir.path().join("minutes-0.jsonl.gz"), member.finish().unwrap()).unwrap();
    let perf = Perf::manual(scripted(Vec::new(), vec![Vec::new()]), Arc::new(|| {}));
    perf.open_disk(dir.path().to_path_buf(), u64::MAX);

    let minutes = perf.minutes(6000, 6000);
    assert_eq!(minutes.len(), 1, "the rollup loads");
    assert_eq!(
        (minutes[0].received, minutes[0].flows.as_ref()),
        (Some(10), None),
        "its traffic reads as not read"
    );
    assert_eq!(Net::new(&perf).traffic(6000, 6059), None);
}
