//! The helper as the app runs it, on a recorded fixture through `--fake` (no kernel needed):
//! what it writes, and that the end of stdin stops it.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn helper() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ve-nettrace"));
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/recorded.txt");
    command
        .args(["--fake", fixture, "--interval-ms", "10"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command
}

/// Waits up to five seconds for `child` to end, and its exit code.
fn exit_code(child: &mut std::process::Child) -> Option<i32> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        assert!(Instant::now() < deadline, "the helper did not end");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn it_reports_what_moved_each_round_and_stops_at_the_end_of_stdin() {
    let mut child = helper().spawn().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut records = Vec::new();
    // Ready, then 2 + 2 + 2 moving keys over the three rounds.
    while records.len() < 7 {
        let mut record = Vec::new();
        out.read_until(0, &mut record).unwrap();
        assert_eq!(record.pop(), Some(0), "records end with NUL: {records:?}");
        records.push(String::from_utf8(record).unwrap());
    }
    assert_eq!(
        records,
        [
            "!ready",
            "flow\t412\tudp\t1.1.1.1\t0\t76\t/usr/lib/systemd/systemd-resolved",
            "flow\t2210\ttcp\t2606:4700::6810:84e5\t18240\t1530\t/usr/lib/firefox/firefox",
            "flow\t412\tudp\t1.1.1.1\t140\t76\t/usr/lib/systemd/systemd-resolved",
            "flow\t2210\tudp\t142.250.74.110\t120000\t3400\t/usr/lib/firefox/firefox",
            "flow\t2210\ttcp\t2606:4700::6810:84e5\t1760\t70\t/usr/lib/firefox/firefox",
            "flow\t2210\tudp\t142.250.74.110\t250000\t6900\t/usr/lib/firefox/firefox",
        ],
        "loopback is left out; a v4-mapped address reads as v4 (a new key, so all of it)"
    );
    drop(child.stdin.take());
    assert_eq!(exit_code(&mut child), Some(0));
}

#[test]
fn input_it_never_takes_ends_it() {
    let mut child = helper().spawn().unwrap();
    child.stdin.as_mut().unwrap().write_all(b"mark /\n").unwrap();
    assert_eq!(exit_code(&mut child), Some(3));
}
