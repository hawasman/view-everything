//! Counts every process's network bytes, per protocol and remote address, and reports them to
//! view-everything, nothing else (ADR-0020).
//!
//! Started by view-everything through pkexec, only after the user asked for complete Traffic on
//! the Network page, and only while the app runs. Usage: `ve-nettrace` (count with eBPF), or
//! `ve-nettrace --fake <fixture> [--interval-ms <ms>]` (replay recorded counts, see [`fake`]).
//!
//! Privileges: loading eBPF programs that read kernel memory needs root (`CAP_BPF` and
//! `CAP_PERFMON`), so the helper runs as root. Its programs read only byte counts and
//! addresses, never payload. It writes records on stdout (see [`record`]), takes no input, and
//! exits at the end of stdin (when the app ends, or stops it) or when its parent dies; any input
//! ends it with [`EXIT_BAD_INPUT`].

mod fake;
#[cfg(target_os = "linux")]
mod linux;
mod record;

use std::io::Read;
use std::path::Path;
use std::thread;
use std::time::Duration;

/// What the helper ends with: the kernel cannot run its programs, input the app would never
/// send, its programs could not be attached, and a wrong command line.
pub const EXIT_NO_EBPF: i32 = 2;
pub const EXIT_BAD_INPUT: i32 = 3;
#[cfg(target_os = "linux")]
pub const EXIT_NOT_ATTACHED: i32 = 4;
pub const EXIT_USAGE: i32 = 64;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // Replaying a fixture is for tests: started through pkexec, the helper runs as root and
    // would read any file it is given.
    let by_pkexec = std::env::var_os("PKEXEC_UID").is_some();
    let code = match args.as_slice() {
        ["--fake", ..] if by_pkexec => {
            eprintln!("ve-nettrace: --fake is not taken when started through pkexec");
            EXIT_USAGE
        }
        [] => {
            watch_stdin();
            live()
        }
        ["--fake", path] => {
            watch_stdin();
            fake::run(Path::new(path), Duration::from_secs(1))
        }
        ["--fake", path, "--interval-ms", ms] if ms.parse::<u64>().is_ok() => {
            watch_stdin();
            fake::run(Path::new(path), Duration::from_millis(ms.parse().unwrap_or(1000)))
        }
        _ => {
            eprintln!("usage: ve-nettrace [--fake <fixture> [--interval-ms <ms>]]");
            EXIT_USAGE
        }
    };
    std::process::exit(code);
}

#[cfg(target_os = "linux")]
fn live() -> i32 {
    linux::run()
}

#[cfg(not(target_os = "linux"))]
fn live() -> i32 {
    eprintln!("ve-nettrace counts with eBPF, on Linux only");
    EXIT_NO_EBPF
}

/// Ends the helper at the end of stdin, the app's way of stopping it; any input ends it as bad.
fn watch_stdin() {
    thread::spawn(|| {
        let mut byte = [0u8; 1];
        let code = match std::io::stdin().read(&mut byte) {
            Ok(0) | Err(_) => 0,
            Ok(_) => EXIT_BAD_INPUT,
        };
        std::process::exit(code);
    });
}
