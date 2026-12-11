//! Requested names (#130): the name a Program asked DNS for, matched to the Destination its
//! answer pointed at, read from `systemd-resolved`'s query monitor (`resolvectl monitor`).
//! The monitor is privileged (polkit asks), so it runs only while its Permission is granted
//! ([`crate::permissions::Kind::ResolverMonitor`]) and only once the user turned it on: opening
//! Network never starts it. Where it does not run, a Destination keeps its reverse-DNS (PTR)
//! name ([`super::names`]).
//!
//! The monitor writes one JSON object per line for each answered query: its `question` (the
//! name asked for) and its `answer` records, whose `address` is the answer's IPv4 or IPv6
//! address as bytes. Each address is remembered with the name and the time it was answered; a
//! Destination at a time takes the name last answered for its address up to then.

use parking_lot::Mutex;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

/// Addresses remembered at most; past it, the oldest answered are forgotten.
const CAPACITY: usize = 8192;
/// Names remembered per address: the latest answers.
const PER_ADDRESS: usize = 8;
/// The longest line read from the monitor; a longer one is skipped.
const MAX_LINE: usize = 64 * 1024;

/// The names asked for, by the address each answer gave.
#[derive(Default)]
pub struct Requested {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Each address's answers, oldest first: (Unix seconds, name).
    by_address: HashMap<IpAddr, VecDeque<(i64, Arc<str>)>>,
    /// Addresses in the order last answered, oldest first, for forgetting past [`CAPACITY`].
    order: VecDeque<IpAddr>,
}

impl Requested {
    /// Remembers that `name` was answered with `addresses` at `time` (Unix seconds).
    pub fn record(&self, time: i64, name: &str, addresses: &[IpAddr]) {
        let name: Arc<str> = name.trim_end_matches('.').into();
        if name.is_empty() {
            return;
        }
        let mut state = self.state.lock();
        for &address in addresses {
            let address = address.to_canonical();
            let answers = state.by_address.entry(address).or_default();
            let fresh = answers.is_empty();
            if answers.back().is_none_or(|(_, n)| *n != name) {
                if answers.len() == PER_ADDRESS {
                    answers.pop_front();
                }
                answers.push_back((time, name.clone()));
            }
            if fresh {
                state.order.push_back(address);
            }
        }
        while state.order.len() > CAPACITY {
            if let Some(old) = state.order.pop_front() {
                state.by_address.remove(&old);
            }
        }
    }

    /// The name last answered with `address` at or before `time`; `None` when none was.
    pub fn name_at(&self, address: IpAddr, time: i64) -> Option<Arc<str>> {
        let state = self.state.lock();
        let answers = state.by_address.get(&address.to_canonical())?;
        answers.iter().rev().find(|(t, _)| *t <= time).map(|(_, n)| n.clone())
    }

    /// The name last answered with `address`, at any time.
    pub fn latest(&self, address: IpAddr) -> Option<Arc<str>> {
        self.name_at(address, i64::MAX)
    }

    /// Forgets every name: the Permission was revoked.
    pub fn clear(&self) {
        *self.state.lock() = State::default();
    }
}

/// One line of `resolvectl monitor --json=short`: the name asked for and the addresses
/// answered. `None` for a line that answered no address (a failure, a record of another type).
pub fn parse_monitor_line(line: &str) -> Option<(String, Vec<IpAddr>)> {
    let value: Value = serde_json::from_str(line).ok()?;
    let name = value
        .get("question")
        .and_then(Value::as_array)
        .and_then(|q| q.first())
        .and_then(|q| q.get("name"))
        .and_then(Value::as_str)?
        .to_owned();
    let addresses: Vec<IpAddr> = value
        .get("answer")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|a| address(a.get("rr")?.get("address")?))
        .collect();
    (!addresses.is_empty()).then_some((name, addresses))
}

/// An answer's address: 4 or 16 bytes, or the address as text.
fn address(value: &Value) -> Option<IpAddr> {
    if let Some(text) = value.as_str() {
        return text.parse().ok();
    }
    let bytes: Vec<u8> = value
        .as_array()?
        .iter()
        .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
        .collect::<Option<_>>()?;
    match bytes.len() {
        4 => Some(IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?))),
        16 => Some(IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?))),
        _ => None,
    }
}

/// Reads the monitor's lines until its output ends, recording each answer at the time `now`
/// gives when it arrives. `first` is called at the first line read.
pub(crate) fn read_monitor(from: impl BufRead, requested: &Requested, now: impl Fn() -> i64, first: impl FnOnce()) {
    let mut first = Some(first);
    for line in from.split(b'\n') {
        let Ok(line) = line else { return };
        if let Some(first) = first.take() {
            first();
        }
        if line.len() > MAX_LINE {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&line) else { continue };
        if let Some((name, addresses)) = parse_monitor_line(text.trim()) {
            requested.record(now(), &name, &addresses);
        }
    }
}

/// A running monitor. Dropping it ends it.
pub struct Monitor {
    child: Arc<Mutex<Child>>,
    _stdin: Option<ChildStdin>,
    stopped: Arc<AtomicBool>,
}

impl Monitor {
    /// Starts the monitor as `command` runs it; what it answers goes to `requested`. `ended` is
    /// called with its exit code and whether it wrote anything, if it ends on its own.
    pub(crate) fn spawn(
        mut command: Command,
        requested: Arc<Requested>,
        ended: impl FnOnce(Option<i32>, bool) + Send + 'static,
    ) -> io::Result<Monitor> {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout was piped");
        let child = Arc::new(Mutex::new(child));
        let stopped = Arc::new(AtomicBool::new(false));
        let (waited, flag) = (child.clone(), stopped.clone());
        thread::Builder::new().name("ve-resolver".into()).spawn(move || {
            let read = AtomicBool::new(false);
            read_monitor(BufReader::new(stdout), &requested, unix_now, || read.store(true, Ordering::Relaxed));
            let code = waited.lock().wait().ok().and_then(|s| s.code());
            if !flag.load(Ordering::Relaxed) {
                ended(code, read.load(Ordering::Relaxed));
            }
        })?;
        Ok(Monitor {
            child,
            _stdin: stdin,
            stopped,
        })
    }
}

impl Drop for Monitor {
    /// Ends the monitor: it runs as the user (only its queries go through polkit), so it can
    /// be killed.
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        // Held only by the reading thread waiting on a monitor whose output already ended:
        // it is exiting, and waiting here could block on one that closed stdout and lingers.
        if let Some(mut child) = self.child.try_lock() {
            let _ = child.kill();
        }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Whether `systemd-resolved` is the system's resolver: `resolv.conf` names its stub.
#[cfg(target_os = "linux")]
fn resolved_is_resolver() -> bool {
    std::fs::read_to_string("/etc/resolv.conf").is_ok_and(|text| {
        text.lines()
            .filter_map(|l| l.trim().strip_prefix("nameserver"))
            .any(|a| matches!(a.trim(), "127.0.0.53" | "127.0.0.54"))
    })
}

/// The problem the monitor's troubles are reported under.
const CAUSE: &str = "resolver";
/// What Destinations are named by without the monitor, as a problem says it.
const PTR_ONLY: &str = "Destinations keep their reverse-DNS names";

impl crate::Engine {
    /// Starts or stops the requested-names monitor. Starting asks for authentication (polkit),
    /// so it happens on and only on the user's request, and only while its Permission is
    /// granted ([`crate::permissions::Kind::ResolverMonitor`]); revoking it stops the monitor
    /// and forgets the names. What keeps it from running is reported as a problem.
    pub fn set_resolver_monitor(&self, on: bool) {
        if !on {
            self.net.monitor.lock().take();
            self.net.requested.clear();
            self.shared.resolve(CAUSE);
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if !resolved_is_resolver() {
                self.shared
                    .report(CAUSE, format!("systemd-resolved is not the resolver here; {PTR_ONLY}"));
                return;
            }
            let mut command = Command::new("resolvectl");
            command.args(["monitor", "--json=short"]);
            self.start_resolver_monitor_with(command);
        }
        #[cfg(not(target_os = "linux"))]
        self.shared
            .report(CAUSE, format!("Requested names need systemd-resolved; {PTR_ONLY}"));
    }

    /// [`Engine::set_resolver_monitor`] on, with the monitor started as `command` runs it: for
    /// tests, with a script writing fixture monitor output.
    pub fn start_resolver_monitor_with(&self, command: Command) {
        if !self.permissions().has(crate::permissions::Kind::ResolverMonitor) {
            return;
        }
        let mut slot = self.net.monitor.lock();
        *slot = None;
        let shared = self.shared.clone();
        let started = Monitor::spawn(command, self.net.requested.clone(), move |code, wrote| {
            let why = match (code, wrote) {
                (Some(0), _) => "The requested-names monitor ended".to_owned(),
                (_, false) => "systemd-resolved refused its query monitor (authentication dismissed or not allowed)".to_owned(),
                (code, true) => format!(
                    "The requested-names monitor ended ({})",
                    code.map_or("killed".to_owned(), |c| format!("exit code {c}"))
                ),
            };
            shared.report(CAUSE, format!("{why}; {PTR_ONLY}"));
        });
        match started {
            Ok(monitor) => {
                *slot = Some(monitor);
                self.shared.resolve(CAUSE);
            }
            Err(e) => self
                .shared
                .report(CAUSE, format!("Could not start the requested-names monitor ({e}); {PTR_ONLY}")),
        }
    }

    /// Whether the requested-names monitor runs now.
    pub fn resolver_monitor_running(&self) -> bool {
        self.net.monitor.lock().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"ifindex":2,"state":"success","question":[{"class":1,"type":1,"name":"example.com"}],"answer":[{"rr":{"key":{"class":1,"type":5,"name":"example.com"},"name":"edge.example.net"},"raw":"x"},{"rr":{"key":{"class":1,"type":1,"name":"edge.example.net"},"address":[93,184,216,34]},"raw":"x"},{"rr":{"key":{"class":1,"type":28,"name":"edge.example.net"},"address":[38,6,40,0,2,32,0,1,2,72,24,147,37,200,25,70]},"raw":"x"}]}"#;

    #[test]
    fn a_monitor_line_gives_the_name_asked_for_and_every_address_answered() {
        let (name, addresses) = parse_monitor_line(ANSWER).unwrap();
        assert_eq!(name, "example.com", "the question's name, not the CNAME target");
        assert_eq!(
            addresses,
            [
                "93.184.216.34".parse::<IpAddr>().unwrap(),
                "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()
            ]
        );
        assert_eq!(parse_monitor_line(r#"{"question":[{"name":"x"}],"state":"nxdomain"}"#), None);
        assert_eq!(parse_monitor_line("not json"), None);
    }

    #[test]
    fn a_destination_takes_the_name_last_answered_for_its_address_up_to_its_time() {
        let requested = Requested::default();
        let a: IpAddr = "93.184.216.34".parse().unwrap();
        requested.record(100, "example.com.", &[a]);
        requested.record(200, "cdn.example.org", &[a]);
        assert_eq!(requested.name_at(a, 99), None, "nothing was asked before");
        assert_eq!(requested.name_at(a, 150).as_deref(), Some("example.com"));
        assert_eq!(requested.name_at(a, 200).as_deref(), Some("cdn.example.org"));
        let mapped: IpAddr = "::ffff:93.184.216.34".parse().unwrap();
        assert_eq!(requested.latest(mapped).as_deref(), Some("cdn.example.org"));
        assert_eq!(requested.latest("1.1.1.1".parse().unwrap()), None);
        requested.clear();
        assert_eq!(requested.latest(a), None);
    }

    #[test]
    fn reading_the_monitor_records_each_line_at_its_arrival() {
        let requested = Requested::default();
        let output = format!("{ANSWER}\ngarbage\n");
        let first = std::cell::Cell::new(false);
        read_monitor(output.as_bytes(), &requested, || 500, || first.set(true));
        assert!(first.get());
        assert_eq!(
            requested.name_at("93.184.216.34".parse().unwrap(), 500).as_deref(),
            Some("example.com")
        );
    }
}
