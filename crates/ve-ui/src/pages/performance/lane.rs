//! Performance's lane on the Timeline dock: CPU use over the last hour, a bar per column, blank
//! where no second was recorded, the Moment's second marked. A press or drag moves the Moment
//! there; with the lane focused, Left and Right step a second (Shift: a minute), Home goes to an
//! hour ago and End back to Live.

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

/// Columns the hour is drawn in: three seconds each.
pub const COLUMNS: usize = 1200;
/// The bars' height.
const BARS_H: f32 = 28.0;

/// What the lane draws: the hour up to `now`.
#[derive(Clone, Default)]
pub struct Lane {
    /// The busiest share of each column, 0 to 1; `None` is a column with no sample.
    pub peaks: Arc<Vec<Option<f32>>>,
    /// Seconds of the hour with a sample.
    pub recorded: usize,
    /// The newest second recorded; the lane ends there.
    pub now: i64,
}

impl Lane {
    /// The hour up to `now` as `perf` recorded it. Takes the recorder's lock, not the Index's.
    pub fn read(perf: &Perf, now: i64) -> Lane {
        let from = now - SPAN + 1;
        Lane {
            peaks: Arc::new(perf.peaks(from, now, COLUMNS, |s| s.cpu.value().and_then(|c| c.busy.value().copied()))),
            recorded: perf.count(from, now),
            now,
        }
    }

    fn from(&self) -> i64 {
        self.now - SPAN + 1
    }
}

/// The second at `x` of a lane `w` wide ending at `now`.
pub fn time_at(x: f32, w: f32, now: i64) -> i64 {
    let fraction = (x / w.max(1.0)).clamp(0.0, 1.0);
    (now - SPAN + 1 + (fraction * (SPAN - 1) as f32).round() as i64).min(now)
}

/// Where a key moves the Moment, or `None` for a key the lane does not take.
pub fn stepped(moment: Moment, key: &Key, shift: bool, now: i64) -> Option<Moment> {
    let from = now - SPAN + 1;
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
    let (from, now) = (lane.from(), lane.now);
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
            let x = ((t - from) as f32 / SPAN as f32 * width).min(width - 2.0);
            shape = shape.rect([x, 0.0, 2.0, height], ink);
        }
        shape
    })
    .key("dock/lane/performance")
    .role("slider")
    .label("Performance lane: CPU over the last hour")
    .w_full()
    .h(BARS_H)
    .focusable(true)
    .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
        if d.phase != Phase::Up {
            scrub(s, Moment::At(time_at(d.x, d.w, now)));
        }
        tx.focus("dock/lane/performance", false);
    })
    .on_key(
        move |s: &mut State, ev: &KeyEvent, _: &mut Tx| match stepped(s.moment, &ev.key, ev.mods.shift, now) {
            Some(to) => {
                scrub(s, to);
                true
            }
            None => false,
        },
    );
    let note = format!("{} of the last hour recorded; blank is a gap", recorded(lane.recorded));
    col().key("dock/lane").w_full().gap(theme::TIGHT).child(bars).child(
        row()
            .w_full()
            .gap(theme::GAP)
            .child(caption("1 h ago", p))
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
    fn the_lane_maps_its_width_to_the_hour() {
        let now = 10_000;
        assert_eq!(time_at(0.0, 600.0, now), now - SPAN + 1);
        assert_eq!(time_at(600.0, 600.0, now), now);
        assert_eq!(time_at(900.0, 600.0, now), now);
        assert_eq!(time_at(-5.0, 600.0, now), now - SPAN + 1);
    }

    #[test]
    fn keys_step_the_moment_and_end_returns_to_live() {
        let now = 10_000;
        assert_eq!(stepped(Moment::Live, &Key::Left, false, now), Some(Moment::At(now - 1)));
        assert_eq!(stepped(Moment::At(500), &Key::Left, true, now), Some(Moment::At(now - SPAN + 1)));
        assert_eq!(stepped(Moment::At(now - 1), &Key::Right, false, now), Some(Moment::At(now)));
        assert_eq!(stepped(Moment::At(now), &Key::Right, false, now), Some(Moment::Live));
        assert_eq!(stepped(Moment::At(9_000), &Key::End, false, now), Some(Moment::Live));
        assert_eq!(stepped(Moment::Live, &Key::Up, false, now), None);
    }
}
