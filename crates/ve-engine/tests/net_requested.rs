//! Requested names through the engine (#130): with the requested-names monitor Permission
//! granted, a Destination is named by the name a Program asked DNS for, matched by address and
//! time from the monitor's output; without it (never granted, or revoked) the reverse-DNS name
//! stays. The monitor here is a shell script writing fixture `resolvectl monitor` lines.
#![cfg(unix)]

use std::fs;
use std::net::IpAddr;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ve_core::CategoryMap;
use ve_engine::perf::{Backend, Counters, ProcessCountersTable, Reading};
use ve_engine::permissions::Kind;
use ve_engine::{Config, Engine};

struct Quiet;

impl Backend for Quiet {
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
    Engine::start_with_perf(config, Arc::new(|| {}), Box::new(Quiet))
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A monitor that writes its PID to `pid_file`, answers `example.com` with 93.184.216.34
/// (through a CNAME), then runs until killed.
fn fake_monitor(pid_file: &Path) -> Command {
    let line = r#"{"state":"success","question":[{"class":1,"type":1,"name":"example.com"}],"answer":[{"rr":{"key":{"class":1,"type":5,"name":"example.com"},"name":"edge.example.net"}},{"rr":{"key":{"class":1,"type":1,"name":"edge.example.net"},"address":[93,184,216,34]}}]}"#;
    let script = format!("echo $$ > '{}'; printf '%s\\n' '{line}'; exec sleep 30", pid_file.display());
    let mut command = Command::new("sh");
    command.args(["-c", &script]);
    command
}

fn alive(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid]).status().is_ok_and(|s| s.success())
}

const DESTINATION: &str = "93.184.216.34";

#[test]
fn granted_the_requested_name_names_the_destination_and_revoked_it_is_forgotten() {
    let data = tempfile::tempdir().unwrap();
    let engine = engine(data.path());
    let pid_file = data.path().join("pid");
    let address: IpAddr = DESTINATION.parse().unwrap();

    // Not granted: nothing starts, the name is not the requested one.
    engine.start_resolver_monitor_with(fake_monitor(&pid_file));
    std::thread::sleep(Duration::from_millis(200));
    assert!(!pid_file.exists() && !engine.resolver_monitor_running());
    assert_ne!(engine.net.destination_name(address).as_deref(), Some("example.com"));

    engine.permissions().grant(Kind::ResolverMonitor, 1_000).unwrap();
    assert_eq!(
        engine
            .permissions()
            .list()
            .iter()
            .map(|p| (p.kind, p.subject.as_str()))
            .collect::<Vec<_>>(),
        [(Kind::ResolverMonitor, "systemd-resolved")]
    );
    engine.start_resolver_monitor_with(fake_monitor(&pid_file));
    wait_for("the requested name", || {
        engine.net.destination_name(address).as_deref() == Some("example.com")
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_eq!(engine.net.destination_name_at(address, now + 1).as_deref(), Some("example.com"));
    assert_ne!(
        engine.net.destination_name_at(address, now - 3600).as_deref(),
        Some("example.com"),
        "an hour ago it had not been asked for"
    );
    let pid = fs::read_to_string(&pid_file).unwrap().trim().to_owned();
    assert!(alive(&pid));

    engine.permissions().revoke(Kind::ResolverMonitor, "systemd-resolved").unwrap();
    assert!(engine.permissions().list().is_empty() && !engine.resolver_monitor_running());
    assert_ne!(
        engine.net.destination_name(address).as_deref(),
        Some("example.com"),
        "PTR names only again"
    );
    wait_for("the monitor to end", || !alive(&pid));
    engine.shutdown();
}

#[test]
fn reading_network_starts_no_monitor() {
    let data = tempfile::tempdir().unwrap();
    let engine = engine(data.path());
    engine.permissions().grant(Kind::ResolverMonitor, 1_000).unwrap();
    // What Network asks when it opens: samples and names. None of it prompts.
    engine.perf.tick(100);
    let _ = engine.net.live();
    let _ = engine.net.destination_name(DESTINATION.parse().unwrap());
    assert!(!engine.resolver_monitor_running());
    engine.shutdown();
}
