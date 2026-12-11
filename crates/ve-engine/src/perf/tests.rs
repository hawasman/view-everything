use std::sync::Arc;

use super::{NoBackend, Perf};
use crate::timeline::Moment;

fn perf() -> Perf {
    Perf::manual(Box::new(NoBackend), Arc::new(|| {}))
}

#[test]
fn an_open_window_keeps_recording_whatever_keep_in_tray_says() {
    let perf = perf();
    perf.set_recording(false);
    perf.set_window(true);
    assert!(perf.is_recording());
    // A Settings change with keep-in-tray off, while the window is open (#155).
    perf.set_recording(false);
    assert!(perf.is_recording());
    perf.set_window(false);
    assert!(!perf.is_recording());
    perf.set_recording(true);
    assert!(perf.is_recording(), "keep-in-tray records with no window");
}

/// Half an hour of seconds with Settings saved every few minutes: Live is always the newest
/// second and no second is a gap, as the window saw it in #155 after ~30 minutes.
#[test]
fn half_an_hour_of_settings_changes_never_stalls_live() {
    let perf = perf();
    perf.set_window(true);
    let start = 1_000_000;
    for t in start..start + 1800 {
        if (t - start) % 180 == 0 {
            perf.set_recording(false);
        }
        perf.tick(t);
        if t > start {
            assert_eq!(perf.at(Moment::Live).map(|s| s.time), Some(t));
        }
    }
    assert_eq!(perf.count(start, start + 1799), 1799, "only the run's first reading primes");
}
