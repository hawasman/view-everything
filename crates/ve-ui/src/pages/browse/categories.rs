//! The Categories under Browse's lists (rc.1's Category breakdown): the Filtered Size of each
//! Category the Query matches, largest first, with its files and share. A row adds its Category
//! to the Query; its chevron lists its largest extensions, each of which adds its own. Its columns are fixed but the bar's, so a narrow list column shortens the bar and
//! never clips Share (#108).

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use ve_core::Category;
use ve_engine::format::{count, size};
use ve_engine::ui::Command;

use crate::commands;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets;

/// The panel's height under the list.
pub const HEIGHT: f32 = 300.0;
const NAME: f32 = 96.0;
const BAR_MIN: f32 = 24.0;
const SIZE: f32 = 68.0;
const FILES: f32 = 56.0;
const SHARE: f32 = 52.0;
/// The least width every column fits in: what the list column keeps.
pub const MIN_W: f32 =
    16.0 + theme::INNER + theme::DOT + theme::INNER + NAME + BAR_MIN + SIZE + FILES + SHARE + 6.0 * theme::INNER + 2.0 * theme::GAP;

/// `term` added to the Query, unless it is there already.
fn with_term(query: &str, term: &str) -> String {
    if query.split_whitespace().any(|t| t.eq_ignore_ascii_case(term)) {
        return query.to_owned();
    }
    let mut text = query.trim_end().to_owned();
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(term);
    text
}

fn cell(words: &str, w: f32, p: &Palette) -> El {
    row()
        .w(w)
        .justify_end()
        .child(text(words).font(theme::SMALL).color(p.muted).truncate())
}

pub fn view(s: &State, p: &Palette) -> El {
    let heading = row()
        .w_full()
        .gap(theme::INNER)
        .center_y()
        .child(text("Categories").font(theme::BODY_STRONG).color(p.text))
        .child(el().grow(1.0))
        .child(widgets::caption("Filtered Size · click to filter", p));
    let mut rows = col().key("categories/rows").w_full().gap(2.0);
    if let Some(view) = &s.browse.view {
        let largest = view.categories.first().map_or(1, |r| r.totals.on_disk.max(1));
        let whole = view.total.on_disk.max(1);
        for r in &view.categories {
            let c: Category = r.category;
            let fraction = r.totals.on_disk as f32 / largest as f32;
            let (colour, track) = (p.category(c), p.raised);
            let bar = rune::canvas_with(move |[w, h], _| {
                rune::Shape::new().rounded_rect([0.0, 0.0, w, h], h / 2.0, track).rounded_rect(
                    [0.0, 0.0, (w * fraction).max(h), h],
                    h / 2.0,
                    colour,
                )
            })
            .grow(1.0)
            .min_w(BAR_MIN)
            .h(6.0)
            .a11y_hidden();
            let open = s.browse.open_categories.contains(&c);
            let chevron = row()
                .key(format!("categories/{}/open", c.name()))
                .role("button")
                .label(if open { "Hide extensions" } else { "Show extensions" })
                .size(16.0, 16.0)
                .center()
                .on_press(move |s: &mut State, _: &mut Tx| {
                    if !s.browse.open_categories.remove(&c) {
                        s.browse.open_categories.insert(c);
                    }
                })
                .child(text(if open { "▾" } else { "▸" }).font(theme::SMALL).color(p.muted).a11y_hidden());
            rows = rows.child(
                row()
                    .key(format!("categories/{}", c.name()))
                    .role("button")
                    .label(format!("Filter by {}", c.name()).as_str())
                    .w_full()
                    .h(theme::CONTROL_H_SMALL)
                    .px(theme::INNER)
                    .gap(theme::INNER)
                    .center_y()
                    .radius(theme::RADIUS_CHIP)
                    .hover(p.active)
                    .on_press(move |s: &mut State, _: &mut Tx| {
                        let text = with_term(&s.query.text, &format!("type:{}", c.name().to_lowercase()));
                        let _ = commands::run(s, Command::Query(text));
                    })
                    .child(chevron)
                    .child(widgets::dot(colour))
                    .child(row().w(NAME).child(text(c.name()).font(theme::SMALL).color(p.text).truncate()))
                    .child(bar)
                    .child(cell(&size(r.totals.on_disk), SIZE, p))
                    .child(cell(&count(r.totals.files), FILES, p))
                    .child(cell(&format!("{:.1}%", r.totals.on_disk as f64 * 100.0 / whole as f64), SHARE, p)),
            );
            if !open {
                continue;
            }
            for (ext, totals) in &r.extensions {
                let term = (ext != "(none)").then(|| format!("ext:{ext}"));
                let label = if term.is_some() { format!(".{ext}") } else { ext.clone() };
                let mut line = row()
                    .key(format!("categories/{}/{ext}", c.name()))
                    .w_full()
                    .h(theme::CONTROL_H_SMALL)
                    .pl(theme::INNER + 16.0 + theme::DOT + 2.0 * theme::INNER)
                    .pr(theme::INNER)
                    .gap(theme::INNER)
                    .center_y()
                    .radius(theme::RADIUS_CHIP)
                    .child(
                        row()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(text(label.as_str()).font(theme::SMALL).color(p.text).truncate()),
                    )
                    .child(cell(&size(totals.on_disk), SIZE, p))
                    .child(cell(&count(totals.files), FILES, p))
                    .child(cell(&format!("{:.1}%", totals.on_disk as f64 * 100.0 / whole as f64), SHARE, p));
                if let Some(term) = term {
                    line = line
                        .role("button")
                        .label(format!("Filter by {label}").as_str())
                        .hover(p.active)
                        .on_press(move |s: &mut State, _: &mut Tx| {
                            let text = with_term(&s.query.text, &term);
                            let _ = commands::run(s, Command::Query(text));
                        });
                }
                rows = rows.child(line);
            }
        }
    }
    col()
        .key("browse/categories")
        .w_full()
        .h(HEIGHT)
        .gap(theme::INNER)
        .padding(theme::GAP)
        .radius(theme::RADIUS_CARD)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(heading)
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(rows))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_category_term_is_added_once() {
        assert_eq!(super::with_term("", "type:video"), "type:video");
        assert_eq!(super::with_term("holiday ", "type:video"), "holiday type:video");
        assert_eq!(super::with_term("holiday TYPE:video", "type:video"), "holiday TYPE:video");
    }
}
