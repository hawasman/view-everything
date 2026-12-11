//! The Traffic helper through the engine (#129, ADR-0020): granted as a Permission, it makes
//! Traffic complete (UDP, other users' Processes); without it Traffic is TCP only and says so;
//! revoking stops it. The helper here is a shell script speaking its protocol, as `ve-nettrace
//! --fake` would: no root, no kernel.
#![cfg(unix)]

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ve_core::CategoryMap;
use ve_engine::net::helper::TCP_ONLY;
use ve_engine::net::{Protocol, Socket, SocketHolder, State, TcpBytes, Traffic};
use ve_engine::perf::{Backend, Counters, ProcessCounters, ProcessCountersTable, ProcessId, Reading};
use ve_engine::permissions::{Kind, Permission};
use ve_engine::timeline::Moment;
use ve_engine::{Config, Engine};

/// firefox's one TCP socket, 1 000 more bytes in at each reading.
struct Firefox {
    readings: u64,
}

impl Backend for Firefox {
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
        Reading::Value(ProcessCountersTable {
            processes: vec![ProcessCounters {
                id: ProcessId { pid: 10, start: 1 },
                ppid: 1,
                name: "firefox".into(),
                cpu_ticks: 0,
                rss: None,
                io: None,
            }],
            boot_time: None,
            ticks_per_second: 100,
        })
    }

    fn connections(&mut self) -> Reading<Vec<Socket>> {
        self.readings += 1;
        Reading::Value(vec![Socket {
            protocol: Protocol::Tcp,
            local: SocketAddr::from(([10, 0, 0, 2], 40_000)),
            remote: SocketAddr::from(([93, 184, 216, 34], 443)),
            state: State::Established,
            holder: SocketHolder::Pid(10),
            inode: 1,
            bytes: Some(TcpBytes {
                received: 1_000 * self.readings,
                sent: 0,
            }),
            program: Some("/usr/lib/firefox/firefox".into()),
        }])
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
    Engine::start_with_perf(config, Arc::new(|| {}), Box::new(Firefox { readings: 0 }))
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A helper that writes its PID to `pid_file`, says it is ready, after `pause` reports
/// systemd-resolved's DNS over UDP and another user's QUIC, then runs until its stdin ends.
fn fake_helper(pid_file: &Path, pause: &str) -> Command {
    let script = format!(
        "echo $$ > '{}'; printf '!ready\\000'; sleep {pause}; \
         printf 'flow\\t412\\tudp\\t1.1.1.1\\t140\\t76\\t/usr/lib/systemd/systemd-resolved\\000'; \
         printf 'flow\\t3301\\tudp\\t142.250.74.110\\t120000\\t3400\\t/opt/Other User/app\\000'; \
         printf 'flow\\t3301\\ttcp\\t127.0.0.1\\t9\\t9\\t/opt/Other User/app\\000'; \
         exec cat",
        pid_file.display()
    );
    let mut command = Command::new("sh");
    command.args(["-c", &script]);
    command
}

fn traffic(engine: &Engine) -> Arc<Traffic> {
    engine.net.live().expect("a sample").traffic.value().expect("traffic").clone()
}

fn alive(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid]).status().is_ok_and(|s| s.success())
}

fn grant(engine: &Engine) {
    engine.permissions().grant(Kind::NetTrace, 1_000).unwrap();
}

#[test]
fn with_the_helper_udp_and_other_users_programs_appear_and_without_it_tcp_only_says_so() {
    let data = tempfile::tempdir().unwrap();
    let engine = engine(data.path());
    for t in [100, 101] {
        engine.perf.tick(t);
    }
    let tcp = traffic(&engine);
    assert_eq!((tcp.complete, tcp.scope()), (false, Some(TCP_ONLY)));
    let programs: Vec<String> = engine.net.programs(&tcp).iter().map(|p| p.program.to_string()).collect();
    assert_eq!(programs, ["/usr/lib/firefox/firefox"]);

    grant(&engine);
    engine.start_net_helper_with(fake_helper(&data.path().join("pid"), "0.3"));
    wait_for("the helper to count", || engine.net_helper_counting());
    // The first reading marks where the helper's counts start; the next takes them.
    engine.perf.tick(103);
    std::thread::sleep(Duration::from_millis(700));
    engine.perf.tick(105);
    let complete = traffic(&engine);
    assert_eq!((complete.complete, complete.scope()), (true, None));
    let programs: Vec<(String, u64, u64)> = engine
        .net
        .programs(&complete)
        .iter()
        .map(|p| (p.program.to_string(), p.received, p.sent))
        .collect();
    assert_eq!(
        programs,
        [
            ("/opt/Other User/app".to_owned(), 120_000, 3_400),
            ("/usr/lib/systemd/systemd-resolved".to_owned(), 140, 76),
        ],
        "UDP and another user's Process, per Program; loopback left out"
    );
    assert_eq!(
        engine.net.at(Moment::At(105)).unwrap().traffic.value().map(|t| t.complete),
        Some(true)
    );
    engine.shutdown();
}

#[test]
fn the_permission_is_granted_listed_and_revoking_it_stops_the_helper() {
    let data = tempfile::tempdir().unwrap();
    let engine = engine(data.path());
    let pid_file = data.path().join("pid");

    // Not granted: nothing starts.
    engine.start_net_helper_with(fake_helper(&pid_file, "0"));
    std::thread::sleep(Duration::from_millis(200));
    assert!(!pid_file.exists() && !engine.net_helper_counting());

    grant(&engine);
    let listed: Vec<Permission> = engine.permissions().list();
    assert_eq!(
        listed.iter().map(|p| (p.kind, p.subject.as_str())).collect::<Vec<_>>(),
        [(Kind::NetTrace, "ve-nettrace")]
    );
    engine.start_net_helper_with(fake_helper(&pid_file, "0"));
    wait_for("the helper to count", || engine.net_helper_counting());
    let pid = fs::read_to_string(&pid_file).unwrap().trim().to_owned();
    assert!(alive(&pid));

    engine.permissions().revoke(Kind::NetTrace, "ve-nettrace").unwrap();
    assert!(engine.permissions().list().is_empty());
    assert!(!engine.net_helper_counting(), "Traffic is TCP only again at once");
    wait_for("the helper to end", || !alive(&pid));
    engine.shutdown();
}
