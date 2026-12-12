//! Network's graph (#132): bytes received (up) and sent (down) over the Timeline dock's range,
//! spike marks along its top and new marks along its foot, the Span shaded. It is drawn twice:
//! large on the page and as the Network lane on the Timeline dock, under the range control.
//!
//! On either, a drag sets the Span; a click on a spike mark sets the Span to that spike; a click
//! elsewhere in the last hour moves the Moment there. With the graph focused, Left and Right
//! choose the spike before or after the Span, and End goes back to Live (clearing the Span).

use std::sync::Arc;

use rune::{Drag, El, Key, KeyEvent, Phase, Shape, Tx, canvas_with, col, el, row};
use ve_engine::net::Spike;
use ve_engine::perf::SPAN;
use ve_engine::timeline::Moment;
use ve_engine::ui::{Command, Span};

use super::model::{Range, View};
use crate::commands;
use crate::controls::segmented;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::caption;

/// Pointer travel under which a press is a click, not a drag.
const CLICK: f32 = 4.0;
/// How near a spike mark a click must land to choose it, in points.
const NEAR: f32 = 6.0;
/// The lane's height on the dock.
const LANE_H: f32 = 40.0;

/// The second at `x` of a graph `w` wide from `from` to `to`.
pub fn time_at(x: f32, w: f32, from: i64, to: i64) -> i64 {
    let fraction = f64::from((x / w.max(1.0)).clamp(0.0, 1.0));
    from + (fraction * (to - from) as f64).round() as i64
}

/// Where second `t` is on a graph `w` wide from `from` to `to`.
pub fn x_of(t: i64, w: f32, from: i64, to: i64) -> f32 {
    ((t - from) as f64 / (to - from).max(1) as f64 * f64::from(w)) as f32
}

/// The spike whose mark is within [`NEAR`] points of `x`, the nearest first.
pub fn spike_at(spikes: &[Spike], x: f32, w: f32, from: i64, to: i64) -> Option<&Spike> {
    spikes
        .iter()
        .map(|s| {
            let (a, b) = (x_of(s.from, w, from, to), x_of(s.to, w, from, to));
            let off = if x < a {
                a - x
            } else if x > b {
                x - b
            } else {
                0.0
            };
            (off, s)
        })
        .filter(|(off, _)| *off <= NEAR)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s)
}

/// The spike Left (`back`) or Right chooses from `span`: the one before or after it, the newest
/// when there is no Span.
pub fn stepped(spikes: &[Spike], span: Option<Span>, back: bool) -> Option<Span> {
    let spike = match (span, back) {
        (None, _) => spikes.last(),
        (Some(s), true) => spikes.iter().rev().find(|x| x.from < s.from),
        (Some(s), false) => spikes.iter().find(|x| x.from > s.from),
    };
    spike.map(span_of)
}

/// The Span a spike covers.
pub fn span_of(spike: &Spike) -> Span {
    Span {
        from: spike.from,
        to: spike.to,
    }
}

/// Sets the Span (or clears it), as `ve ui span` does.
pub fn set_span(s: &mut State, span: Option<Span>) {
    let _ = commands::run(s, Command::Span(span));
}

/// A bar's height for `bytes` of the busiest slice's `top`, in `room` points: on a square-root
/// scale, so a spike leaves the rest of the range readable; anything moved shows a point.
pub fn bar(bytes: u64, top: u64, room: f32) -> f32 {
    if bytes == 0 {
        return 0.0;
    }
    ((bytes as f64 / top.max(1) as f64).sqrt() as f32 * room).max(1.0)
}

/// What the canvas draws.
struct Picture {
    view: Arc<View>,
    span: Option<Span>,
    cursor: Option<i64>,
}

fn paint(pic: &Picture, [w, h]: [f32; 2], p: &Palette) -> Shape {
    let (up, down, base, mark, fresh, ink) = (p.accent, p.accent.alpha(0.5), p.border, p.warning, p.muted, p.text);
    let v = &pic.view;
    let (from, to) = (v.from, v.to);
    let n = v.graph.len().max(1);
    let column = w / n as f32;
    let mid = (h / 2.0).round();
    let top = v.graph.iter().flatten().map(|b| b.received.max(b.sent)).max().unwrap_or(0).max(1);
    let room = mid - 6.0;
    let mut shape = Shape::with_capacity(2 * n + v.spikes.len() + v.new.len() + 5);
    if let Some(span) = pic.span {
        let (a, b) = (x_of(span.from, w, from, to).max(0.0), x_of(span.to, w, from, to).min(w));
        if b >= 0.0 && a <= w {
            shape = shape.rect([a, 0.0, (b - a).max(6.0), h], p.accent.alpha(0.16));
            shape = shape.rect([a, 0.0, 1.0, h], p.accent);
            shape = shape.rect([(b - 1.0).max(a), 0.0, 1.0, h], p.accent);
        }
    }
    shape = shape.rect([0.0, mid, w, 1.0], base);
    for (i, b) in v.graph.iter().enumerate() {
        let Some(b) = b else { continue };
        let left = i as f32 * column;
        let (r, s) = (bar(b.received, top, room), bar(b.sent, top, room));
        shape = shape.rect([left, mid - r, column.max(1.0), r], up);
        shape = shape.rect([left, mid + 1.0, column.max(1.0), s], down);
    }
    for spike in &v.spikes {
        let (a, b) = (x_of(spike.from, w, from, to), x_of(spike.to, w, from, to));
        let width = (b - a).max(4.0);
        shape = shape.rect([a.min(w - width).max(0.0), 0.0, width, 4.0], mark);
    }
    for new in &v.new {
        let x = x_of(new.time, w, from, to).min(w - 2.0).max(0.0);
        shape = shape.rect([x, h - 5.0, 2.0, 5.0], fresh);
    }
    if let Some(t) = pic.cursor {
        let x = x_of(t, w, from, to).min(w - 2.0).max(0.0);
        shape = shape.rect([x, 0.0, 2.0, h], ink);
    }
    shape
}

/// The graph keyed `key`, `height` tall.
pub fn view(key: &'static str, s: &State, height: f32, p: &Palette) -> El {
    let me = &s.network;
    let (from, to) = (me.view.from, me.view.to);
    let cursor = match s.moment {
        Moment::At(t) if (from..=to).contains(&t) => Some(t),
        _ => None,
    };
    let pic = Picture {
        view: me.view.clone(),
        span: s.span,
        cursor,
    };
    let (hit, keys) = (me.view.clone(), me.view.clone());
    let palette = *p;
    canvas_with(move |size, _| paint(&pic, size, &palette))
        .key(key)
        .role("slider")
        .label("Network graph: received up, sent down, over the range; spike marks at the top, new marks at the foot")
        .w_full()
        .h(height)
        .focusable(true)
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
            tx.focus(key, false);
            let dragged = d.dx.abs() >= CLICK;
            match d.phase {
                Phase::Down => {}
                Phase::Move if dragged => {
                    set_span(
                        s,
                        Some(Span::between(time_at(d.start_x, d.w, from, to), time_at(d.x, d.w, from, to))),
                    );
                }
                Phase::Move => {}
                Phase::Up if dragged => {}
                Phase::Up => match spike_at(&hit.spikes, d.x, d.w, from, to) {
                    Some(x) => set_span(s, Some(span_of(x))),
                    None => {
                        let t = time_at(d.x, d.w, from, to);
                        // Only the last hour has seconds to show at a Moment.
                        if t > to - SPAN {
                            let _ = commands::run(s, Command::Moment(Moment::At(t)));
                        }
                    }
                },
            }
        })
        .on_key(move |s: &mut State, ev: &KeyEvent, _: &mut Tx| match ev.key {
            Key::Left | Key::Right => {
                if let Some(span) = stepped(&keys.spikes, s.span, ev.key == Key::Left) {
                    set_span(s, Some(span));
                }
                true
            }
            Key::End => {
                let _ = commands::run(s, Command::Moment(Moment::Live));
                true
            }
            _ => false,
        })
}

/// The Network lane on the Timeline dock: the range control, then the graph.
pub fn lane(s: &State, p: &Palette) -> El {
    let range = s.network.range;
    let picker = segmented(
        "dock/lane/range",
        &Range::ALL.map(Range::label),
        range.index(),
        p,
        |s: &mut State, i, _: &mut Tx| s.network.range = Range::ALL[i],
    );
    let note = match s.span {
        Some(_) => "Back to Live clears the Span",
        None => "Drag to choose a Span · click a spike mark to choose it",
    };
    col()
        .key("dock/lane")
        .w_full()
        .gap(theme::TIGHT)
        .child(
            row()
                .w_full()
                .gap(theme::GAP)
                .center_y()
                .child(picker)
                .child(view("dock/lane/network", s, LANE_H, p).grow(1.0).min_w(0.0)),
        )
        .child(
            row()
                .w_full()
                .gap(theme::GAP)
                .child(caption(&format!("{} ago", range.label()), p).key("dock/lane/from"))
                .child(el().grow(1.0))
                .child(caption(note, p).key("dock/lane/note"))
                .child(el().grow(1.0))
                .child(caption("Now", p)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ve_engine::net::Bytes;

    fn spike(from: i64, to: i64) -> Spike {
        Spike {
            from,
            to,
            moved: Bytes::default(),
            top: None,
            destination_name: None,
        }
    }

    #[test]
    fn the_graph_maps_its_width_to_its_range() {
        assert_eq!(time_at(0.0, 600.0, 1_000, 4_600), 1_000);
        assert_eq!(time_at(600.0, 600.0, 1_000, 4_600), 4_600);
        assert_eq!(time_at(300.0, 600.0, 1_000, 4_600), 2_800);
        assert_eq!(time_at(-9.0, 600.0, 1_000, 4_600), 1_000);
        assert_eq!(x_of(2_800, 600.0, 1_000, 4_600), 300.0);
    }

    #[test]
    fn a_click_near_a_spike_mark_finds_it() {
        // Two spikes on a 600-point graph of an hour: one at 100–103 points, one at 400.
        let (from, to) = (0, 3_600);
        let spikes = [spike(600, 619), spike(2_400, 2_459)];
        assert_eq!(spike_at(&spikes, 101.0, 600.0, from, to), Some(&spikes[0]));
        assert_eq!(spike_at(&spikes, 96.0, 600.0, from, to), Some(&spikes[0]), "within six points");
        assert_eq!(spike_at(&spikes, 90.0, 600.0, from, to), None);
        assert_eq!(spike_at(&spikes, 405.0, 600.0, from, to), Some(&spikes[1]));
    }

    #[test]
    fn left_and_right_choose_the_spike_before_and_after_the_span() {
        let spikes = [spike(100, 159), spike(500, 559), spike(900, 959)];
        assert_eq!(stepped(&spikes, None, true), Some(Span { from: 900, to: 959 }));
        let at = Some(Span { from: 500, to: 559 });
        assert_eq!(stepped(&spikes, at, true), Some(Span { from: 100, to: 159 }));
        assert_eq!(stepped(&spikes, at, false), Some(Span { from: 900, to: 959 }));
        assert_eq!(stepped(&spikes, Some(Span { from: 900, to: 959 }), false), None);
        assert_eq!(stepped(&[], None, true), None);
    }
}
