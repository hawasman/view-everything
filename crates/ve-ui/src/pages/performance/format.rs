//! How Performance words its readings, as rc.1 did: a reading the platform cannot take says
//! "unsupported", one unknown this second says "—", never zero.

use chrono::{Local, TimeZone};
use ve_engine::format::size;
use ve_engine::perf::{CoreKind, Cpu, Disk, Io, Reading};

/// What a reading that has no reader on this platform says.
pub const UNSUPPORTED: &str = "unsupported";
/// What a reading that is unknown this second says: never zero.
pub const UNKNOWN: &str = "—";

/// A second in local time: the clock time within the last day, the date before that.
pub fn when(time: i64, now: i64) -> String {
    let Some(at) = Local.timestamp_opt(time, 0).earliest() else {
        return UNKNOWN.to_owned();
    };
    if (now - time).abs() < 24 * 3600 {
        at.format("%H:%M:%S").to_string()
    } else {
        at.format("%Y-%m-%d").to_string()
    }
}

/// The machine's or a core's busy share: "42 %".
pub fn share(reading: &Reading<f32>) -> String {
    reading
        .value()
        .map_or_else(|| UNKNOWN.to_owned(), |v| format!("{:.0} %", v * 100.0))
}

/// A Process's CPU share, to a tenth of a percent: most are well under one.
pub fn process_share(reading: &Reading<f32>) -> String {
    reading
        .value()
        .map_or_else(|| UNKNOWN.to_owned(), |v| format!("{:.1} %", v * 100.0))
}

/// Bytes per second.
pub fn rate(reading: &Reading<u64>) -> String {
    reading.value().map_or_else(|| UNKNOWN.to_owned(), |&v| format!("{}/s", size(v)))
}

pub fn bytes(reading: &Reading<u64>) -> String {
    reading.value().map_or_else(|| UNKNOWN.to_owned(), |&b| size(b))
}

/// One side of a Process's I/O per second.
pub fn io_rate(reading: &Reading<Io>, part: fn(&Io) -> u64) -> String {
    reading
        .value()
        .map_or_else(|| UNKNOWN.to_owned(), |io| format!("{}/s", size(part(io))))
}

/// The sum of a rate over every disk; unknown if any disk's is.
pub fn total(disks: &[Disk], rate: impl Fn(&Disk) -> &Reading<u64>) -> Reading<u64> {
    disks.iter().try_fold(0, |sum, d| rate(d).value().map(|v| sum + v)).into()
}

/// "16 logical CPUs · 8 performance, 8 efficiency".
pub fn core_summary(cpu: &Cpu) -> String {
    let count = |kind| cpu.cores.iter().filter(|c| c.kind == kind).count();
    let (p, e) = (count(CoreKind::Performance), count(CoreKind::Efficiency));
    let n = cpu.cores.len();
    if p + e > 0 {
        format!("{n} logical CPUs · {p} performance, {e} efficiency")
    } else {
        format!("{n} logical CPUs")
    }
}

/// "2 h 05 min", "3 min 12 s", "4.2 s".
pub fn duration(seconds: f64) -> String {
    let whole = seconds as u64;
    match whole {
        0..60 => format!("{seconds:.1} s"),
        60..3600 => format!("{} min {:02} s", whole / 60, whole % 60),
        _ => format!("{} h {:02} min", whole / 3600, whole % 3600 / 60),
    }
}

/// "42 min", "18 s".
pub fn recorded(seconds: usize) -> String {
    if seconds >= 60 {
        format!("{} min", seconds / 60)
    } else {
        format!("{seconds} s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use ve_engine::perf::Core;

    #[test]
    fn unknown_and_unsupported_are_never_zero() {
        assert_eq!(share(&Reading::Unsupported), UNKNOWN);
        assert_eq!(rate(&Reading::Value(2048)), "2.00 KB/s");
        assert_eq!(process_share(&Reading::Value(0.0042)), "0.4 %");
        let disks = [
            Disk {
                name: Arc::from("sda"),
                read: Reading::Value(1),
                write: Reading::Value(2),
            },
            Disk {
                name: Arc::from("sdb"),
                read: Reading::Unsupported,
                write: Reading::Value(3),
            },
        ];
        assert_eq!(total(&disks, |d| &d.write), Reading::Value(5));
        assert_eq!(total(&disks, |d| &d.read), Reading::Unsupported);
    }

    #[test]
    fn cores_are_counted_by_kind_when_the_kernel_tells_them_apart() {
        let core = |id, kind| Core {
            id,
            kind,
            busy: Reading::Value(0.5),
        };
        let mixed = Cpu {
            busy: Reading::Value(0.5),
            cores: vec![core(0, CoreKind::Performance), core(1, CoreKind::Efficiency)],
        };
        assert_eq!(core_summary(&mixed), "2 logical CPUs · 1 performance, 1 efficiency");
        let alike = Cpu {
            busy: Reading::Value(0.5),
            cores: vec![core(0, CoreKind::Unknown)],
        };
        assert_eq!(core_summary(&alike), "1 logical CPUs");
    }

    #[test]
    fn durations_read_in_the_largest_two_units() {
        assert_eq!(duration(4.25), "4.2 s");
        assert_eq!(duration(192.0), "3 min 12 s");
        assert_eq!(duration(7500.0), "2 h 05 min");
        assert_eq!(recorded(2520), "42 min");
        assert_eq!(recorded(18), "18 s");
    }
}
