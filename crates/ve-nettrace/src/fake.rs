//! `--fake <fixture>`: replays recorded snapshots of the kernel's counts instead of counting,
//! for tests and for working on the app without root or eBPF (CI cannot load eBPF). A fixture
//! holds one snapshot per step, each line one process's cumulative counts with one remote
//! address, as the live helper reads them from its map:
//!
//! ```text
//! # step pid protocol address received sent program
//! 0 300 udp 1.1.1.1 0 64 /usr/lib/systemd/systemd-resolved
//! ```

use crate::record::{self, Counts, Key, Protocol, Tracker};
use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::path::Path;
use std::thread;
use std::time::Duration;

/// The last step a fixture may name: a fixture is a few seconds of recorded counts.
const MAX_STEP: usize = 100_000;

/// One snapshot: the counts, and each PID's Program.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub counts: Vec<(Key, Counts)>,
    pub programs: HashMap<u32, String>,
}

/// The steps of fixture `text`, in order; an error names the first line that is not one.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps: Vec<Step> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || format!("line {}: not `step pid protocol address received sent program`", n + 1);
        let mut fields = line.splitn(7, ' ');
        let mut next = || fields.next().ok_or_else(bad);
        let step: usize = next()?.parse().map_err(|_| bad())?;
        let pid: u32 = next()?.parse().map_err(|_| bad())?;
        let protocol = Protocol::parse(next()?).ok_or_else(bad)?;
        let address: IpAddr = next()?.parse().map_err(|_| bad())?;
        let received: u64 = next()?.parse().map_err(|_| bad())?;
        let sent: u64 = next()?.parse().map_err(|_| bad())?;
        let program = next()?.to_owned();
        if step > MAX_STEP {
            return Err(format!("line {}: a step past {MAX_STEP}", n + 1));
        }
        if step < steps.len().saturating_sub(1) {
            return Err(format!("line {}: steps go in order", n + 1));
        }
        steps.resize_with(steps.len().max(step + 1), Step::default);
        let at = &mut steps[step];
        at.counts.push((Key { pid, protocol, address }, Counts { received, sent }));
        at.programs.insert(pid, program);
    }
    Ok(steps)
}

/// Replays fixture `path`, one step every `interval`, then waits to be stopped.
pub fn run(path: &Path, interval: Duration) -> i32 {
    let steps = match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
        Ok(steps) => steps,
        Err(e) => {
            eprintln!("ve-nettrace: {}: {e}", path.display());
            return crate::EXIT_USAGE;
        }
    };
    let mut out = io::stdout().lock();
    if record::write_ready(&mut out).is_err() {
        return 0;
    }
    let mut tracker = Tracker::default();
    for step in steps {
        thread::sleep(interval);
        let moved = tracker.moved(step.counts);
        let program = |pid: u32| step.programs.get(&pid).cloned().unwrap_or_else(|| pid.to_string());
        if record::write_moved(&mut out, &moved, program).is_err() {
            return 0;
        }
    }
    // Stopped by the end of stdin (see `watch_stdin`), as the live helper is.
    loop {
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixture_is_one_snapshot_per_step() {
        let steps = parse(
            "# step pid protocol address received sent program\n\
             0 300 udp 1.1.1.1 0 64 /usr/lib/systemd/systemd-resolved\n\
             1 300 udp 1.1.1.1 200 128 /usr/lib/systemd/systemd-resolved\n\
             1 400 tcp 2606:4700::1111 5000 10 /opt/Some App/app\n",
        )
        .unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1].counts.len(), 2);
        assert_eq!(steps[1].programs[&400], "/opt/Some App/app");
        assert_eq!(
            parse("0 300 icmp 1.1.1.1 0 0 x").unwrap_err(),
            "line 1: not `step pid protocol address received sent program`"
        );
        assert!(parse("1 1 tcp 1.1.1.1 0 0 x\n0 1 tcp 1.1.1.1 0 0 x").is_err());
    }
}
