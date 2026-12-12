//! The Filters column beside the Treemap (rc.1's Filters panel): a form over the Query text.
//! Opening it reads the clauses it can show as fields; every edit writes the whole text back in a
//! fixed order (`form`), and the Query box, the lists and the Treemap follow.

mod form;

use chrono::{Datelike as _, Duration, Local, NaiveDate};
use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use ve_core::Category;
use ve_engine::ui::Command;

use crate::commands;
use crate::controls;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};
pub use form::{Dates, Field, Filters, Unit};

/// The column's width.
pub const WIDTH: f32 = 240.0;

/// The column's state: the form, and a text field for each typed value.
pub struct FiltersState {
    pub open: bool,
    form: Filters,
    /// The Query text the form was read from or last wrote.
    text: String,
    name: TextEdit,
    ext: TextEdit,
    regex: TextEdit,
    min: TextEdit,
    max: TextEdit,
    from: TextEdit,
    to: TextEdit,
}

impl Default for FiltersState {
    fn default() -> FiltersState {
        FiltersState {
            open: false,
            form: Filters::read(""),
            text: String::new(),
            name: TextEdit::new(""),
            ext: TextEdit::new(""),
            regex: TextEdit::new(""),
            min: TextEdit::new(""),
            max: TextEdit::new(""),
            from: TextEdit::new(""),
            to: TextEdit::new(""),
        }
    }
}

impl FiltersState {
    /// How many fields other than Name add a term: what "Filters · N" counts.
    pub fn active(&self) -> usize {
        self.form.active()
    }

    /// Puts the form's values in the text fields (after it was read from the Query).
    fn fill(&mut self) {
        let f = &self.form;
        let date = |d: Option<NaiveDate>| d.map(|d| d.to_string()).unwrap_or_default();
        for (edit, value) in [
            (&mut self.name, f.name.value.clone()),
            (&mut self.ext, f.ext.value.clone()),
            (&mut self.regex, f.regex.value.clone()),
            (&mut self.min, f.size.value.0.amount.clone()),
            (&mut self.max, f.size.value.1.amount.clone()),
            (&mut self.from, date(f.modified.value.0)),
            (&mut self.to, date(f.modified.value.1)),
        ] {
            if edit.text != value {
                edit.replace_text(value);
            }
        }
    }

    /// The form with what was typed in the text fields since: each field typed in is ticked.
    fn typed(&self) -> Filters {
        let mut f = self.form.clone();
        let take = |on: &mut bool, value: &mut String, typed: &str| {
            if value != typed {
                typed.clone_into(value);
                *on = true;
            }
        };
        take(&mut f.name.on, &mut f.name.value, &self.name.text);
        take(&mut f.ext.on, &mut f.ext.value, &self.ext.text);
        take(&mut f.regex.on, &mut f.regex.value, &self.regex.text);
        take(&mut f.size.on, &mut f.size.value.0.amount, &self.min.text);
        take(&mut f.size.on, &mut f.size.value.1.amount, &self.max.text);
        // A date applies once it is a whole date, or cleared.
        for (typed, value) in [(&self.from.text, &mut f.modified.value.0), (&self.to.text, &mut f.modified.value.1)] {
            if let Some(date) = parse_date(typed)
                && *value != date
            {
                *value = date;
                f.modified.on = true;
            }
        }
        f
    }
}

/// A typed date: `Some(None)` when cleared, `None` while it is not a whole `YYYY-MM-DD` yet.
fn parse_date(typed: &str) -> Option<Option<NaiveDate>> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(None);
    }
    (typed.len() == 10).then_some(())?;
    typed.parse().ok().map(Some)
}

/// Follows the Query and the text fields, at the start of a frame: a Query typed elsewhere is
/// read into the form; a field typed in writes the Query. Returns whether the view must run again.
pub fn poll(s: &mut State) -> bool {
    let f = &mut s.browse.filters;
    if s.query.text != f.text {
        f.form = f.form.reload(&s.query.text);
        f.text.clone_from(&s.query.text);
        f.fill();
        return true;
    }
    let typed = f.typed();
    if typed == f.form {
        return false;
    }
    edit(s, |f| *f = typed);
    true
}

/// Applies `change` to the form and puts the Query text it now describes in the Query box.
fn edit(s: &mut State, change: impl FnOnce(&mut Filters)) {
    let f = &mut s.browse.filters;
    let before = f.form.clone();
    change(&mut f.form);
    if f.form == before {
        return;
    }
    let text = f.form.write();
    f.text.clone_from(&text);
    if text != s.query.text {
        let _ = commands::run(s, Command::Query(text));
    }
}

/// Removes the clauses the column wrote from the Query, keeping its scope and free-typed terms.
fn reset(s: &mut State) {
    let f = &mut s.browse.filters;
    let text = f.form.reset_text();
    f.form = Filters::read(&text);
    f.text.clone_from(&text);
    f.fill();
    let _ = commands::run(s, Command::Query(text));
}

/// A filter as the column stacks it: its switch and name above its control.
fn section(key: &str, label: &str, on: bool, set: fn(&mut Filters, bool), body: El, p: &Palette) -> El {
    col()
        .key(format!("filters/{key}"))
        .w_full()
        .gap(theme::INNER)
        .child(controls::switch_row(
            &format!("filters/{key}/on"),
            label,
            on,
            false,
            p,
            move |s: &mut State, on, _: &mut Tx| edit(s, |f| set(f, on)),
        ))
        .child(body)
}

/// A text field of the column, the full width.
fn field(key: &str, label: &str, value: &TextEdit, hint: &str, p: &Palette, get: fn(&mut State) -> &mut TextEdit) -> El {
    controls::field_box(controls::field(key, label, value, hint, false, p, get), p)
}

fn categories(f: &Filters, p: &Palette) -> El {
    let mut chips = row().key("filters/categories").w_full().flex_wrap().gap(theme::TIGHT);
    for category in Category::ALL {
        let on = f.categories.value.contains(&category);
        chips = chips.child(widgets::button(
            &format!("filters/category/{}", category.name()),
            category.name(),
            if on { Kind::Primary } else { Kind::Ghost },
            false,
            p,
            move |s: &mut State, _: &mut Tx| {
                edit(s, |f| {
                    let list = &mut f.categories.value;
                    if on {
                        list.retain(|&c| c != category);
                    } else {
                        list.push(category);
                        // The written order stays the same whatever order they were picked in.
                        list.sort_by_key(|c| Category::ALL.iter().position(|a| a == c));
                    }
                    f.categories.on = true;
                });
            },
        ));
    }
    chips
}

/// One end of the size range: its amount and units, which wrap under it in a narrow column.
fn bound(label: &str, key: &str, value: &TextEdit, b: &form::Bound, max: bool, p: &Palette, get: fn(&mut State) -> &mut TextEdit) -> El {
    let units: Vec<&str> = Unit::ALL.iter().map(|u| u.label()).collect();
    let chosen = Unit::ALL.iter().position(|&u| u == b.unit).unwrap_or(2);
    let mut r = row()
        .key(format!("filters/{key}"))
        .w_full()
        .flex_wrap()
        .gap(theme::TIGHT)
        .center_y()
        .child(
            row()
                .gap(theme::INNER)
                .center_y()
                .child(text(label).font(theme::SMALL).color(p.muted).w(56.0))
                .child(
                    row()
                        .w(80.0)
                        .h(theme::CONTROL_H_SMALL)
                        .px(theme::INNER)
                        .center_y()
                        .radius(theme::RADIUS_CONTROL)
                        .fill(p.surface)
                        .border(1.0, if b.invalid() { p.negative } else { p.border })
                        .child(controls::field(&format!("filters/{key}/amount"), label, value, "—", false, p, get)),
                ),
        )
        .child(controls::segmented(
            &format!("filters/{key}/unit"),
            &units,
            chosen,
            p,
            move |s: &mut State, i, _: &mut Tx| {
                edit(s, |f| {
                    let b = if max { &mut f.size.value.1 } else { &mut f.size.value.0 };
                    b.unit = Unit::ALL[i];
                    f.size.on = true;
                });
            },
        ));
    if b.invalid() {
        r = r.child(text("not a number").font(theme::SMALL).color(p.negative));
    }
    r
}

/// The Modified presets, and the range as two dates.
fn dates(s: &State, p: &Palette) -> El {
    let f = &s.browse.filters;
    let today = Local::now().date_naive();
    let presets: [(&str, Dates); 5] = [
        ("Today", (Some(today), None)),
        ("Last 7 days", (Some(today - Duration::days(6)), None)),
        ("Last 30 days", (Some(today - Duration::days(29)), None)),
        ("This year", (today.with_ordinal(1), None)),
        (
            "Older than a year",
            (None, today.with_year(today.year() - 1).or(Some(today - Duration::days(365)))),
        ),
    ];
    let mut chips = row().key("filters/dm/presets").w_full().flex_wrap().gap(theme::TIGHT);
    for (label, range) in presets {
        chips = chips.child(widgets::button(
            &format!("filters/dm/{label}"),
            label,
            Kind::Ghost,
            false,
            p,
            move |s: &mut State, _: &mut Tx| {
                edit(s, |f| f.modified = Field { on: true, value: range });
                s.browse.filters.fill();
            },
        ));
    }
    let bad = |edit: &TextEdit| parse_date(&edit.text).is_none();
    let date = |key: &str, label: &str, value: &TextEdit, get: fn(&mut State) -> &mut TextEdit| {
        row()
            .w_full()
            .gap(theme::INNER)
            .center_y()
            .child(text(label).font(theme::SMALL).color(p.muted).w(56.0))
            .child(
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .h(theme::CONTROL_H_SMALL)
                    .px(theme::INNER)
                    .center_y()
                    .radius(theme::RADIUS_CONTROL)
                    .fill(p.surface)
                    .border(1.0, if bad(value) { p.negative } else { p.border })
                    .child(controls::field(key, label, value, "YYYY-MM-DD", false, p, get)),
            )
    };
    col()
        .w_full()
        .gap(theme::INNER)
        .child(chips)
        .child(date("filters/dm/from", "from", &f.from, |s| &mut s.browse.filters.from))
        .child(date("filters/dm/to", "until", &f.to, |s| &mut s.browse.filters.to))
}

/// The column.
pub fn view(s: &State, p: &Palette) -> El {
    let f = &s.browse.filters;
    let form = &f.form;
    let name = col()
        .w_full()
        .gap(theme::TIGHT)
        .child(field("filters/name/text", "Name contains", &f.name, "part of a name", p, |s| {
            &mut s.browse.filters.name
        }))
        .children(
            form.name_has_query_syntax()
                .then(|| widgets::caption("Some terms are only editable as text.", p)),
        );
    let size = col()
        .w_full()
        .gap(theme::INNER)
        .child(bound("at least", "size/min", &f.min, &form.size.value.0, false, p, |s| {
            &mut s.browse.filters.min
        }))
        .child(bound("at most", "size/max", &f.max, &form.size.value.1, true, p, |s| {
            &mut s.browse.filters.max
        }));
    let body = col()
        .key("filters/body")
        .w_full()
        .gap(theme::GAP)
        .padding(theme::GAP)
        .child(section("name", "Name contains", form.name.on, |f, on| f.name.on = on, name, p))
        .child(section(
            "ext",
            "Extensions",
            form.ext.on,
            |f, on| f.ext.on = on,
            field("filters/ext/text", "Extensions", &f.ext, "mp4;mkv", p, |s| {
                &mut s.browse.filters.ext
            }),
            p,
        ))
        .child(section(
            "type",
            "Category",
            form.categories.on,
            |f, on| f.categories.on = on,
            categories(form, p),
            p,
        ))
        .child(section("size", "Size", form.size.on, |f, on| f.size.on = on, size, p))
        .child(section(
            "dm",
            "Modified",
            form.modified.on,
            |f, on| f.modified.on = on,
            dates(s, p),
            p,
        ))
        .child(section(
            "regex",
            "Regex",
            form.regex.on,
            |f, on| f.regex.on = on,
            field("filters/regex/text", "Regex", &f.regex, "matches the name", p, |s| {
                &mut s.browse.filters.regex
            }),
            p,
        ))
        .child(row().w_full().child(rune::el().grow(1.0)).child(widgets::button(
            "filters/reset",
            "Reset",
            Kind::Ghost,
            false,
            p,
            |s: &mut State, _: &mut Tx| reset(s),
        )));
    col()
        .key("browse/filters")
        .w(WIDTH)
        .h_full()
        .min_h(0.0)
        .radius(theme::RADIUS_CARD)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(
            col()
                .key("filters/scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(body),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_applies_once_it_is_whole_or_cleared() {
        assert_eq!(parse_date(""), Some(None));
        assert_eq!(parse_date("2026-1"), None);
        assert_eq!(parse_date("2026-13-01"), None);
        assert_eq!(parse_date("2026-11-30"), Some("2026-11-30".parse().ok()));
    }

    #[test]
    fn typing_in_a_field_writes_the_query_and_a_typed_query_fills_the_fields() {
        let mut s = State::default();
        s.browse.filters.ext.replace_text("pdf");
        assert!(poll(&mut s));
        assert_eq!(s.query.text, "ext:pdf");
        assert_eq!(s.browse.filters.active(), 1);
        // The Query box typed over it: the form follows, and an unticked field keeps its text.
        s.query.replace_text("holiday size:>=1gb");
        assert!(poll(&mut s));
        assert_eq!(s.browse.filters.min.text, "1");
        assert_eq!(s.browse.filters.ext.text, "pdf");
        assert!(!s.browse.filters.form.ext.on);
        assert!(!poll(&mut s), "nothing more to follow");
        reset(&mut s);
        assert_eq!(s.query.text, "holiday");
    }
}
