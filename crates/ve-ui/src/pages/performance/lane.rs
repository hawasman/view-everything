//! Performance's lane on the Timeline dock: CPU use over the recorded stretch of the last hour
//! (at least a minute), a bar per column, blank where no second was recorded, the Moment's
//! second marked. The lane starts at the oldest recorded second, so a few minutes of recording
//! fill its width and a press reaches each of them (#146). A press or drag moves the Moment
//! there; with the lane focused, Left and Right step a second (Shift: a minute), Home goes to
//! the lane's start and End back to Live.

use std::sync::Arc;

use rune::{Drag, El, Key, KeyEvent, Phase, Shape, Tx, canvas_with, col, el, row};
use ve_engine::perf::{Perf, SPAN};
use ve_engine::timeline::Moment;
use ve_engine::ui::Command;

use super::format::recorded;
use crate::commands;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::caption;

/// Columns the lane is drawn in at most: three seconds each over a whole hour.
pub const COLUMNS: usize = 1200;
/// The shortest stretch the lane shows, so a few seconds of recording are not a few wide bars.
const MIN_SPAN: i64 = 60;
/// The bars' height.
const BARS_H: f32 = 28.0;

/// What the lane draws: `from` to `now`.
#[derive(Clone, Default)]
pub struct Lane {
    /// The busiest share of each column, 0 to 1; `None` is a column with no sample.
    pub peaks: Arc<Vec<Option<f32>>>,
    /// Seconds of the lane with a sample.
    pub recorded: usize,
    /// The lane's first second: the oldest recorded one of the last hour (at least
    /// [`MIN_SPAN`] before `now`).
    pub from: i64,
    /// The newest second recorded; the lane ends there.
    pub now: i64,
}

impl Lane {
    /// The recorded stretch of the hour up to `now` as `perf` recorded it. Takes the
    /// recorder's lock, not the Index's.
    pub fn read(perf: &Perf, now: i64) -> Lane {
        let hour = now - SPAN + 1;
        let oldest = match perf.gaps(hour, now).first() {
            Some(&(first, last)) if first == hour => last + 1,
            _ => hour,
        };
        let from = start(oldest, now);
        let buckets = COLUMNS.min((now - from + 1) as usize);
        Lane {
            peaks: Arc::new(perf.peaks(from, now, buckets, |s| s.cpu.value().and_then(|c| c.busy.value().copied()))),
            recorded: perf.count(from, now),
            from,
            now,
        }
    }

    /// Seconds the lane spans.
    fn span(&self) -> i64 {
        (self.now - self.from + 1).max(1)
    }
}

/// The lane's first second for a recording that starts at `oldest`: no earlier than an hour
/// before `now`, no later than [`MIN_SPAN`] before it.
fn start(oldest: i64, now: i64) -> i64 {
    oldest.min(now - MIN_SPAN + 1).max(now - SPAN + 1)
}

/// The second at `x` of a lane `w` wide from `from` to `now`.
pub fn time_at(x: f32, w: f32, from: i64, now: i64) -> i64 {
    let fraction = (x / w.max(1.0)).clamp(0.0, 1.0);
    (from + (fraction * (now - from) as f32).round() as i64).min(now)
}

/// Where a key moves the Moment on a lane from `from` to `now`, or `None` for a key the lane
/// does not take.
pub fn stepped(moment: Moment, key: &Key, shift: bool, from: i64, now: i64) -> Option<Moment> {
    let at = match moment {
        Moment::Live => now,
        Moment::At(t) => t,
    };
    let step = if shift { 60 } else { 1 };
    let to = match key {
        Key::Left => (at - step).max(from),
        Key::Right if at + step > now => return Some(Moment::Live),
        Key::Right => at + step,
        Key::Home => from,
        Key::End => return Some(Moment::Live),
        _ => return None,
    };
    Some(Moment::At(to))
}

fn scrub(s: &mut State, to: Moment) {
    let _ = commands::run(s, Command::Moment(to));
}

pub fn view(s: &State, p: &Palette) -> El {
    let lane = &s.performance.lane;
    let (from, now, span) = (lane.from, lane.now, lane.span());
    let cursor = match s.moment {
        Moment::At(t) if (from..=now).contains(&t) => Some(t),
        _ => None,
    };
    let peaks = lane.peaks.clone();
    let (accent, base, ink) = (p.accent, p.border, p.text);
    let bars = canvas_with(move |[width, height], _| {
        let columns = peaks.len().max(1);
        let column = width / columns as f32;
        let mut shape = Shape::with_capacity(2 * columns + 1);
        for (i, v) in peaks.iter().enumerate() {
            // No sample in the column: a gap, left blank.
            let Some(v) = *v else { continue };
            let left = i as f32 * column;
            shape = shape.rect([left, height - 1.0, column, 1.0], base);
            let h = (v * (height - 2.0)).max(1.0);
            shape = shape.rect([left, height - 1.0 - h, column, h], accent);
        }
        if let Some(t) = cursor {
            let x = ((t - from) as f32 / span as f32 * width).min(width - 2.0);
            shape = shape.rect([x, 0.0, 2.0, height], ink);
        }
        shape
    })
    .key("dock/lane/performance")
    .role("slider")
    .label("Performance lane: CPU over the recorded stretch of the last hour")
    .w_full()
    .h(BARS_H)
    .focusable(true)
    .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
        if d.phase != Phase::Up {
            scrub(s, Moment::At(time_at(d.x, d.w, from, now)));
        }
        tx.focus("dock/lane/performance", false);
    })
    .on_key(
        move |s: &mut State, ev: &KeyEvent, _: &mut Tx| match stepped(s.moment, &ev.key, ev.mods.shift, from, now) {
            Some(to) => {
                scrub(s, to);
                true
            }
            None => false,
        },
    );
    let note = format!("{} of the last hour recorded; blank is a gap", recorded(lane.recorded));
    let start = if span >= SPAN {
        "1 h ago".to_owned()
    } else {
        format!("{} ago", recorded(span as usize))
    };
    col().key("dock/lane").w_full().gap(theme::TIGHT).child(bars).child(
        row()
            .w_full()
            .gap(theme::GAP)
            .child(caption(&start, p).key("dock/lane/from"))
            .child(el().grow(1.0))
            .child(caption(&note, p).key("dock/lane/note"))
            .child(el().grow(1.0))
            .child(caption("Now", p)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lane_maps_its_width_to_its_stretch() {
        let (from, now) = (10_000 - SPAN + 1, 10_000);
        assert_eq!(time_at(0.0, 600.0, from, now), from);
        assert_eq!(time_at(600.0, 600.0, from, now), now);
        assert_eq!(time_at(900.0, 600.0, from, now), now);
        assert_eq!(time_at(-5.0, 600.0, from, now), from);
        // Two recorded minutes fill the width: a pixel of 600 is a fifth of a second.
        let from = now - 119;
        assert_eq!(time_at(300.0, 600.0, from, now), now - 59);
    }

    #[test]
    fn the_lane_starts_at_the_oldest_recorded_second() {
        let now = 10_000;
        assert_eq!(start(now - 300, now), now - 300);
        // A few seconds recorded still span a minute; older than an hour is cut at the hour.
        assert_eq!(start(now - 5, now), now - MIN_SPAN + 1);
        assert_eq!(start(0, now), now - SPAN + 1);
    }

    #[test]
    fn keys_step_the_moment_and_end_returns_to_live() {
        let (from, now) = (10_000 - SPAN + 1, 10_000);
        assert_eq!(stepped(Moment::Live, &Key::Left, false, from, now), Some(Moment::At(now - 1)));
        assert_eq!(stepped(Moment::At(from + 30), &Key::Left, true, from, now), Some(Moment::At(from)));
        assert_eq!(stepped(Moment::At(now - 1), &Key::Right, false, from, now), Some(Moment::At(now)));
        assert_eq!(stepped(Moment::At(now), &Key::Right, false, from, now), Some(Moment::Live));
        assert_eq!(stepped(Moment::At(9_000), &Key::End, false, from, now), Some(Moment::Live));
        assert_eq!(
            stepped(Moment::At(9_900), &Key::Home, false, now - 119, now),
            Some(Moment::At(now - 119))
        );
        assert_eq!(stepped(Moment::Live, &Key::Up, false, from, now), None);
    }
}
