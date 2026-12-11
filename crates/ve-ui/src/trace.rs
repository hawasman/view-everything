//! Frame tracing, as ve-app's: with `VE_FRAME_TRACE=<ms>` in the environment, every drawn frame
//! whose work on the UI thread (`update_ms + encode_ms`, `App::on_frame_encoded`) takes at
//! least that long prints `frame-trace: <view> took N ms` to stderr, `<view>` being the page
//! the frame drew. Unset, nothing is timed.

use std::cell::Cell;
use std::sync::LazyLock;

use rune::{FrameEncoded, FrameOutcome};

static THRESHOLD: LazyLock<Option<f64>> = LazyLock::new(|| threshold(std::env::var("VE_FRAME_TRACE").ok().as_deref()));

thread_local! {
    /// The page the last view built.
    static VIEW: Cell<&'static str> = const { Cell::new("shell") };
}

/// The threshold in ms that `VE_FRAME_TRACE`'s value sets; a value that is not a number means 8.
fn threshold(value: Option<&str>) -> Option<f64> {
    value.map(|v| v.trim().parse().unwrap_or(8.0))
}

/// Whether frames are timed at all.
pub fn enabled() -> bool {
    THRESHOLD.is_some()
}

/// Notes which page the view is building, for the next frame's line.
pub fn showing(page: &'static str) {
    VIEW.with(|v| v.set(page));
}

/// The line for a frame of `took` ms, if it is slow enough to print.
fn line(view: &str, took: f64, limit: f64) -> Option<String> {
    (took >= limit).then(|| format!("frame-trace: Shell/{view} took {took:.1} ms"))
}

/// `App::on_frame_encoded`.
pub fn frame(frame: &FrameEncoded) {
    let Some(limit) = *THRESHOLD else { return };
    if frame.outcome() != FrameOutcome::Drawn {
        return;
    }
    let took = frame.update_ms().unwrap_or(0.0) + frame.encode_ms().unwrap_or(0.0);
    if let Some(line) = line(VIEW.with(Cell::get), took, limit) {
        eprintln!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_sets_the_threshold() {
        assert_eq!(threshold(None), None);
        assert_eq!(threshold(Some("16")), Some(16.0));
        assert_eq!(threshold(Some(" 1 ")), Some(1.0));
        assert_eq!(threshold(Some("yes")), Some(8.0));
    }

    #[test]
    fn only_slow_frames_print_naming_the_page() {
        assert_eq!(line("browse", 3.0, 8.0), None);
        assert_eq!(
            line("browse", 12.34, 8.0).as_deref(),
            Some("frame-trace: Shell/browse took 12.3 ms")
        );
    }
}
