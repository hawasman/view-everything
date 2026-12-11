//! The engine's end of the opt-in `ve-nettrace` helper (ADR-0020), which makes Traffic
//! complete: every protocol and every user's Processes, where without it Traffic is TCP only and
//! the user's own Processes ([`TCP_ONLY`]).
//!
//! The helper (a separate program) runs as root, started with pkexec only after the user asked
//! for it and holds its Permission, and only while the app runs. It counts with eBPF and writes
//! NUL-terminated records to its stdout: `!ready` once counting, then
//! `flow\t<pid>\t<tcp|udp>\t<address>\t<received>\t<sent>\t<program>` for what each process
//! moved with each remote address since its last round. It takes no input and exits at the end
//! of its stdin, which is how the engine stops it (it is root's process: it cannot be killed
//! from here).

use super::{Bytes, Flow, Traffic};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

/// What Traffic covers without the helper, as Network says it.
pub const TCP_ONLY: &str = "TCP only, your processes";

/// The helper's file name, in the packaged libexec folder or next to the app.
pub const HELPER: &str = "ve-nettrace";
const LIBEXEC: &str = "/usr/libexec/view-everything";
/// The longest record: a path can be no longer than `PATH_MAX`, plus the numbers before it.
const MAX_RECORD: usize = 4096 + 128;

/// The helper pkexec will run: it must have an absolute path.
pub fn find_helper() -> Option<PathBuf> {
    // Only the packaged path is trusted with root; a helper beside the app is for development.
    let packaged = Path::new(LIBEXEC).join(HELPER);
    if packaged.is_file() {
        return Some(packaged);
    }
    let beside = std::env::current_exe().ok()?.with_file_name(HELPER);
    (cfg!(debug_assertions) && beside.is_file()).then_some(beside)
}

/// The helper's exit codes, as `ve-nettrace` names them (`EXIT_NO_EBPF`, `EXIT_NOT_ATTACHED`),
/// and pkexec's for a dismissed or failed authentication.
const EXIT_NO_EBPF: i32 = 2;
const EXIT_NOT_ATTACHED: i32 = 4;
const EXIT_DISMISSED: i32 = 126;
const EXIT_NOT_AUTHORIZED: i32 = 127;

/// Whether a helper that ended with `code` was refused at its authentication prompt.
pub fn refused(code: Option<i32>) -> bool {
    matches!(code, Some(EXIT_DISMISSED | EXIT_NOT_AUTHORIZED))
}

/// What a helper that ended without being asked to means for the user.
pub fn describe_exit(code: Option<i32>) -> String {
    match code {
        Some(EXIT_DISMISSED) => "Authentication was dismissed".to_owned(),
        Some(EXIT_NOT_AUTHORIZED) => "Authentication failed or the Traffic helper is not allowed to run".to_owned(),
        Some(EXIT_NO_EBPF) => "This kernel cannot run the Traffic helper (it needs Linux 5.8 or later with BTF)".to_owned(),
        Some(EXIT_NOT_ATTACHED) => "The Traffic helper could not attach to this kernel's network functions".to_owned(),
        Some(c) => format!("The Traffic helper stopped (exit code {c})"),
        None => "The Traffic helper was stopped by a signal".to_owned(),
    }
}

/// The most Program and Destination pairs held between two takes; counts for new pairs past it
/// are dropped, so a helper flooding records cannot grow the engine without bound.
const MAX_PENDING: usize = 65_536;

/// What the helper counted since the recorder last took it, per Program and Destination.
#[derive(Default)]
pub(crate) struct Complete {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The newest helper run registered.
    newest: u64,
    /// The run counting now (it said `!ready`, and has not ended).
    counting: Option<u64>,
    /// The second the recorder last took the counts; `None` until its first take.
    since: Option<i64>,
    pending: HashMap<(Arc<str>, IpAddr), Bytes>,
    /// One allocation per Program.
    programs: HashSet<Arc<str>>,
}

impl Complete {
    /// A new helper run; it counts from [`Complete::start`] on. Only the newest run can start,
    /// so a helper switched off and on again never has two runs counting.
    pub(crate) fn register(&self) -> u64 {
        let mut state = self.state.lock();
        state.newest += 1;
        state.newest
    }

    /// Helper run `run` counts from now on, if it is the newest. What was counted before is
    /// dropped: it cannot be told over which seconds it was.
    pub(crate) fn start(&self, run: u64) {
        let mut state = self.state.lock();
        if run == state.newest {
            state.counting = Some(run);
            state.since = None;
            state.pending.clear();
        }
    }

    /// Helper run `run` ended or was stopped; an older run ending late changes nothing.
    pub(crate) fn stop(&self, run: u64) {
        let mut state = self.state.lock();
        if state.counting == Some(run) {
            state.counting = None;
            state.since = None;
            state.pending.clear();
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.state.lock().counting.is_some()
    }

    /// Adds what `program` moved with `address`, as helper run `run` counted it.
    pub(crate) fn add(&self, run: u64, program: &str, address: IpAddr, received: u64, sent: u64) {
        let mut state = self.state.lock();
        if state.counting != Some(run) {
            return;
        }
        let program = match state.programs.get(program) {
            Some(p) => p.clone(),
            None => {
                let p: Arc<str> = program.into();
                state.programs.insert(p.clone());
                p
            }
        };
        let key = (program, address.to_canonical());
        if state.pending.len() >= MAX_PENDING && !state.pending.contains_key(&key) {
            return;
        }
        let bytes = state.pending.entry(key).or_default();
        bytes.received = bytes.received.saturating_add(received);
        bytes.sent = bytes.sent.saturating_add(sent);
    }

    /// The Traffic counted since the last take, as of second `now`; `None` while no helper
    /// counts, and at the first take after one started, which only marks where the next counts
    /// from.
    pub(crate) fn take(&self, now: i64) -> Option<Traffic> {
        let mut state = self.state.lock();
        state.counting?;
        let Some(since) = state.since.replace(now).filter(|&s| s < now) else {
            // Counted over seconds it cannot tell: the next take counts from here.
            state.pending.clear();
            return None;
        };
        let mut flows: Vec<Flow> = state
            .pending
            .drain()
            .map(|((program, destination), bytes)| Flow {
                program,
                destination,
                received: bytes.received,
                sent: bytes.sent,
            })
            .collect();
        // Programs no longer counted are let go; the Flows hold the ones just taken.
        state.programs.retain(|p| Arc::strong_count(p) > 1);
        flows.sort_by(super::traffic::most_first);
        Some(Traffic {
            time: now,
            seconds: u32::try_from(now - since).unwrap_or(u32::MAX),
            flows,
            complete: true,
        })
    }
}

/// A running helper. Dropping it ends the helper and its counts.
pub struct NetHelper {
    stdin: Option<ChildStdin>,
    stopped: Arc<AtomicBool>,
    complete: Arc<Complete>,
    /// Its run in `complete`.
    run: u64,
}

impl NetHelper {
    /// Starts the helper as `command` runs it (`pkexec ve-nettrace`, or a fake in tests); its
    /// counts go to `complete`. `ready` is called once it counts (after authentication), `ended`
    /// with its exit code ([`describe_exit`], [`refused`]) if it ends on its own.
    pub(crate) fn spawn(
        mut command: Command,
        complete: Arc<Complete>,
        ready: impl FnOnce() + Send + 'static,
        ended: impl FnOnce(Option<i32>) + Send + 'static,
    ) -> io::Result<NetHelper> {
        let mut child: Child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout was piped");
        let stopped = Arc::new(AtomicBool::new(false));
        let run = complete.register();
        let (flag, live, counts) = (stopped.clone(), stopped.clone(), complete.clone());
        thread::Builder::new().name("ve-nettrace".into()).spawn(move || {
            read_records(
                BufReader::new(stdout),
                || {
                    // A helper switched off while the password prompt was open counts nothing.
                    if !live.load(Ordering::Relaxed) {
                        counts.start(run);
                        ready();
                    }
                },
                |program, address, received, sent| counts.add(run, program, address, received, sent),
            );
            counts.stop(run);
            let code = child.wait().ok().and_then(|s| s.code());
            if !flag.load(Ordering::Relaxed) {
                ended(code);
            }
        })?;
        Ok(NetHelper {
            stdin,
            stopped,
            complete,
            run,
        })
    }
}

impl Drop for NetHelper {
    /// Ends the helper by closing its stdin.
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.complete.stop(self.run);
        self.stdin.take();
    }
}

/// Reads the helper's records until its output ends: `ready` at `!ready`, `flow` for each
/// count. A record that is not one is skipped.
pub(crate) fn read_records(mut from: impl BufRead, ready: impl FnOnce(), mut flow: impl FnMut(&str, IpAddr, u64, u64)) {
    let mut ready = Some(ready);
    let mut record = Vec::new();
    loop {
        record.clear();
        match (&mut from).take(MAX_RECORD as u64 + 1).read_until(0, &mut record) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if record.pop() != Some(0) {
            // Longer than any record, or cut off at the end: skip to the next NUL.
            if from.skip_until(0).is_err() {
                return;
            }
            continue;
        }
        let Ok(text) = std::str::from_utf8(&record) else { continue };
        if text == "!ready" {
            if let Some(ready) = ready.take() {
                ready();
            }
            continue;
        }
        let mut fields = text.splitn(7, '\t');
        let parsed = (|| {
            if fields.next()? != "flow" {
                return None;
            }
            let _pid: u32 = fields.next()?.parse().ok()?;
            let _protocol = fields.next().filter(|p| matches!(*p, "tcp" | "udp"))?;
            let address: IpAddr = fields.next()?.parse().ok()?;
            let received: u64 = fields.next()?.parse().ok()?;
            let sent: u64 = fields.next()?.parse().ok()?;
            Some((fields.next()?, address, received, sent))
        })();
        if let Some((program, address, received, sent)) = parsed
            && !address.to_canonical().is_loopback()
        {
            flow(program, address, received, sent);
        }
    }
}

impl crate::Engine {
    /// Starts or stops the Traffic helper. Starting asks for authentication (pkexec), so it
    /// happens on and only on the user's request, and only while the helper's Permission is
    /// granted ([`crate::permissions::Kind::NetTrace`]); revoking it stops the helper. What
    /// keeps it from running is reported as a problem.
    pub fn set_net_helper(&self, on: bool) {
        if !on {
            self.net_helper.lock().take();
            self.shared.resolve(CAUSE);
            return;
        }
        #[cfg(target_os = "linux")]
        {
            let Some(program) = find_helper() else {
                self.shared.report(
                    CAUSE,
                    format!("Complete Traffic needs the {HELPER} helper, which was not found; Traffic is {TCP_ONLY}"),
                );
                return;
            };
            let mut command = Command::new("pkexec");
            command.arg(program);
            self.start_net_helper_with(command);
        }
        #[cfg(not(target_os = "linux"))]
        self.shared
            .report(CAUSE, "Complete Traffic needs Linux; Traffic is not read here".to_owned());
    }

    /// [`Engine::set_net_helper`] on, with the helper started as `command` runs it instead of
    /// through pkexec: for tests and development, with `ve-nettrace --fake`.
    pub fn start_net_helper_with(&self, command: Command) {
        if !self.permissions().has(crate::permissions::Kind::NetTrace) {
            return;
        }
        let mut slot = self.net_helper.lock();
        if slot.is_some() && !self.net_helper_ended.load(Ordering::Relaxed) {
            return;
        }
        *slot = None;
        self.net_helper_ended.store(false, Ordering::Relaxed);
        let (ready_shared, shared, ended_flag) = (self.shared.clone(), self.shared.clone(), self.net_helper_ended.clone());
        let started = NetHelper::spawn(
            command,
            self.perf.store().complete.clone(),
            move || ready_shared.resolve(CAUSE),
            move |code| {
                ended_flag.store(true, Ordering::Relaxed);
                let why = describe_exit(code);
                // Refused at the prompt: the Permission was not given after all.
                let why = match refused(code).then(|| shared.permissions.forget(crate::permissions::Kind::NetTrace)) {
                    Some(Ok(())) => format!("{why}; the Traffic helper Permission was not granted"),
                    Some(Err(e)) => format!("{why}; {e}"),
                    None => why,
                };
                shared.report(CAUSE, format!("{why}; Traffic is {TCP_ONLY}"));
            },
        );
        match started {
            Ok(helper) => *slot = Some(helper),
            Err(e) => self
                .shared
                .report(CAUSE, format!("Could not start the Traffic helper ({e}); Traffic is {TCP_ONLY}")),
        }
    }

    /// Whether the Traffic helper counts now: Traffic is complete.
    pub fn net_helper_counting(&self) -> bool {
        self.perf.store().complete.is_active()
    }
}

/// The problem the helper's troubles are reported under.
const CAUSE: &str = "nettrace";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_counts_per_program_and_address_after_ready() {
        let mut got = Vec::new();
        let mut was_ready = false;
        read_records(
            &b"!ready\0flow\t412\tudp\t1.1.1.1\t140\t76\t/usr/lib/systemd/systemd-resolved\0\
               flow\t1\ticmp\t1.1.1.1\t1\t1\tx\0flow\t2\ttcp\t127.0.0.1\t5\t5\tlocal\0junk\0\
               flow\t2210\ttcp\t2606:4700::1\t9\t0\t/opt/My App/a\tb\0flow\t3\ttcp\t1.1.1.1\t1"[..],
            || was_ready = true,
            |program, address, received, sent| got.push((program.to_owned(), address, received, sent)),
        );
        assert!(was_ready);
        assert_eq!(
            got,
            [
                ("/usr/lib/systemd/systemd-resolved".to_owned(), "1.1.1.1".parse().unwrap(), 140, 76),
                ("/opt/My App/a\tb".to_owned(), "2606:4700::1".parse().unwrap(), 9, 0),
            ],
            "an unknown protocol, loopback, junk and a record cut off are skipped"
        );
    }

    #[test]
    fn the_recorder_takes_what_was_counted_since_its_last_take() {
        let complete = Complete::default();
        let run = complete.register();
        complete.add(run, "/usr/bin/curl", "1.1.1.1".parse().unwrap(), 1, 1);
        assert_eq!(complete.take(100), None, "not counting");
        complete.start(run);
        complete.add(run, "/usr/bin/curl", "1.1.1.1".parse().unwrap(), 5, 5);
        assert_eq!(complete.take(100), None, "the first take marks the start");
        complete.add(run, "/usr/bin/curl", "1.1.1.1".parse().unwrap(), 300, 30);
        complete.add(run, "/usr/bin/curl", "::ffff:1.1.1.1".parse().unwrap(), 100, 10);
        complete.add(run, "/usr/lib/systemd/systemd-resolved", "1.1.1.1".parse().unwrap(), 50, 50);
        let traffic = complete.take(102).unwrap();
        assert_eq!((traffic.time, traffic.seconds, traffic.complete), (102, 2, true));
        let flows: Vec<(&str, u64, u64)> = traffic.flows.iter().map(|f| (&*f.program, f.received, f.sent)).collect();
        assert_eq!(flows, [("/usr/bin/curl", 400, 40), ("/usr/lib/systemd/systemd-resolved", 50, 50)]);
        assert_eq!(complete.take(104).unwrap().flows, [], "taken");
    }

    #[test]
    fn a_helper_switched_off_and_on_again_counts_only_the_new_run() {
        let complete = Complete::default();
        let old = complete.register();
        complete.start(old);
        // Switched off: the old helper's output is still being read while a new one starts.
        complete.stop(old);
        let new = complete.register();
        complete.start(old);
        assert!(!complete.is_active(), "an older run never starts again");
        complete.start(new);
        complete.add(old, "/usr/bin/old", "1.1.1.1".parse().unwrap(), 9, 9);
        complete.stop(old);
        assert!(complete.is_active(), "the old run ending late does not stop the new one");
        assert_eq!(complete.take(100), None);
        complete.add(new, "/usr/bin/new", "1.1.1.1".parse().unwrap(), 1, 2);
        let traffic = complete.take(102).unwrap();
        let flows: Vec<(&str, u64, u64)> = traffic.flows.iter().map(|f| (&*f.program, f.received, f.sent)).collect();
        assert_eq!(flows, [("/usr/bin/new", 1, 2)]);
    }
}
