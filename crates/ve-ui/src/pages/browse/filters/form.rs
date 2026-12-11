//! The Filters column's form over the Query text (as rc.1's): reading the clauses it can show as
//! fields, and writing the whole text back in a fixed order. Clauses the form cannot show (`|`
//! across modifiers, `!`, repeats, other comparisons) stay verbatim in Name contains.

use chrono::NaiveDate;
use ve_core::Category;
use ve_core::query::{ClauseSource, WordSource, clauses};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    B,
    KB,
    MB,
    GB,
    TB,
}

impl Unit {
    pub const ALL: [Unit; 5] = [Unit::B, Unit::KB, Unit::MB, Unit::GB, Unit::TB];

    pub fn label(self) -> &'static str {
        match self {
            Unit::B => "B",
            Unit::KB => "KB",
            Unit::MB => "MB",
            Unit::GB => "GB",
            Unit::TB => "TB",
        }
    }

    /// The unit a Query size ends with; the parser accepts `k` and `kb` alike.
    fn parse(suffix: &str) -> Option<Unit> {
        Some(match suffix.to_ascii_lowercase().as_str() {
            "" | "b" => Unit::B,
            "k" | "kb" => Unit::KB,
            "m" | "mb" => Unit::MB,
            "g" | "gb" => Unit::GB,
            "t" | "tb" => Unit::TB,
            _ => return None,
        })
    }
}

/// One end of the size range: an amount as typed (empty for no bound) and its unit.
#[derive(Clone, PartialEq, Debug)]
pub struct Bound {
    pub amount: String,
    pub unit: Unit,
}

impl Bound {
    pub fn empty() -> Bound {
        Bound {
            amount: String::new(),
            unit: Unit::MB,
        }
    }

    /// Reads `1.5gb`; `None` when the text is not a plain size.
    fn parse(text: &str) -> Option<Bound> {
        let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
        let (amount, suffix) = text.split_at(split);
        amount.parse::<f64>().ok()?;
        Some(Bound {
            amount: amount.to_owned(),
            unit: Unit::parse(suffix)?,
        })
    }

    /// The bound as Query text, or `None` when empty or not a number.
    fn term(&self) -> Option<String> {
        let amount = self.amount.trim();
        amount.parse::<f64>().ok()?;
        Some(format!("{amount}{}", self.unit.label().to_ascii_lowercase()))
    }

    pub fn invalid(&self) -> bool {
        let amount = self.amount.trim();
        !amount.is_empty() && amount.parse::<f64>().is_err()
    }
}

/// A field with the checkbox that decides whether it is written.
#[derive(Clone, PartialEq, Debug)]
pub struct Field<T> {
    pub on: bool,
    pub value: T,
}

pub type Dates = (Option<NaiveDate>, Option<NaiveDate>);

#[derive(Clone, PartialEq, Debug)]
pub struct Filters {
    /// Plain name text, plus every clause the other fields cannot show, as typed.
    pub name: Field<String>,
    /// Extensions separated by `;`.
    pub ext: Field<String>,
    pub categories: Field<Vec<Category>>,
    pub size: Field<(Bound, Bound)>,
    pub modified: Field<Dates>,
    pub regex: Field<String>,
}

impl Filters {
    /// The form for Query `text`.
    pub fn read(text: &str) -> Filters {
        let mut form = Filters {
            name: Field {
                on: true,
                value: String::new(),
            },
            ext: Field {
                on: false,
                value: String::new(),
            },
            categories: Field {
                on: false,
                value: Vec::new(),
            },
            size: Field {
                on: false,
                value: (Bound::empty(), Bound::empty()),
            },
            modified: Field {
                on: false,
                value: (None, None),
            },
            regex: Field {
                on: false,
                value: String::new(),
            },
        };
        for clause in clauses(text) {
            if !form.take(&clause) {
                if !form.name.value.is_empty() {
                    form.name.value.push(' ');
                }
                form.name.value.push_str(clause.source);
            }
        }
        form
    }

    /// Fills the field `clause` belongs to, unless that field is already filled or the clause
    /// says more than the field can.
    fn take(&mut self, clause: &ClauseSource) -> bool {
        let modifier = |m: &str| clause.words.iter().all(|w| !w.negated && w.modifier == Some(m));
        let single = |m: &str| clause.words.len() == 1 && modifier(m);
        let value = &clause.words[0].value;
        if single("ext") && !self.ext.on {
            self.ext = Field {
                on: true,
                value: value.clone(),
            };
        } else if single("regex") && !self.regex.on {
            self.regex = Field {
                on: true,
                value: value.clone(),
            };
        } else if single("size") && !self.size.on {
            let Some(range) = size_range(value) else {
                return false;
            };
            self.size = Field { on: true, value: range };
        } else if single("dm") && !self.modified.on {
            let Some(range) = date_range(value) else {
                return false;
            };
            self.modified = Field { on: true, value: range };
        } else if modifier("type") && !self.categories.on {
            let parsed: Option<Vec<Category>> = clause.words.iter().map(|w: &WordSource| Category::parse(&w.value)).collect();
            let Some(categories) = parsed else {
                return false;
            };
            self.categories = Field {
                on: true,
                value: categories,
            };
        } else {
            return false;
        }
        true
    }

    /// The Query text the form describes: name, ext, type, size, dm, regex.
    pub fn write(&self) -> String {
        let mut terms: Vec<String> = Vec::new();
        if self.name.on && !self.name.value.trim().is_empty() {
            terms.push(self.name.value.trim().to_owned());
        }
        terms.extend(self.terms());
        terms.join(" ")
    }

    /// The Query text with only the clauses the other fields wrote removed: Name, which holds the
    /// scope and every free-typed term, stays as it is.
    pub fn reset_text(&self) -> String {
        let mut kept = Filters::read("");
        kept.name = Field {
            on: true,
            value: self.name.value.clone(),
        };
        kept.write()
    }

    /// The terms of every field except Name, which is what "Filters · N" counts.
    fn terms(&self) -> impl Iterator<Item = String> {
        let ext = (self.ext.on && !self.ext.value.trim().is_empty()).then(|| format!("ext:{}", quoted(self.ext.value.trim())));
        let types = (self.categories.on && !self.categories.value.is_empty()).then(|| {
            let words: Vec<String> = self
                .categories
                .value
                .iter()
                .map(|c| format!("type:{}", c.name().to_lowercase()))
                .collect();
            words.join("|")
        });
        let size = if self.size.on {
            match (self.size.value.0.term(), self.size.value.1.term()) {
                (Some(min), Some(max)) => Some(format!("size:{min}..{max}")),
                (Some(min), None) => Some(format!("size:>={min}")),
                (None, Some(max)) => Some(format!("size:<={max}")),
                (None, None) => None,
            }
        } else {
            None
        };
        let modified = if self.modified.on {
            match self.modified.value {
                (Some(from), Some(to)) => Some(format!("dm:{from}..{to}")),
                (Some(from), None) => Some(format!("dm:>={from}")),
                (None, Some(to)) => Some(format!("dm:<={to}")),
                (None, None) => None,
            }
        } else {
            None
        };
        let regex = (self.regex.on && !self.regex.value.is_empty()).then(|| format!("regex:{}", quoted(&self.regex.value)));
        [ext, types, size, modified, regex].into_iter().flatten()
    }

    /// How many fields other than Name add a term.
    pub fn active(&self) -> usize {
        self.terms().count()
    }

    /// Whether Name holds clauses that are more than plain words.
    pub fn name_has_query_syntax(&self) -> bool {
        clauses(&self.name.value)
            .iter()
            .any(|c| c.words.len() > 1 || c.words.iter().any(|w| w.negated || w.modifier.is_some()))
    }

    /// The form for Query `text` typed elsewhere (the Query box): fields the user unticked are
    /// not in the text, so they keep what was typed in them, unticked.
    pub fn reload(&self, text: &str) -> Filters {
        fn keep<T: Clone>(new: &mut Field<T>, old: &Field<T>) {
            if !new.on {
                *new = Field {
                    on: false,
                    value: old.value.clone(),
                };
            }
        }
        let mut form = Filters::read(text);
        keep(&mut form.ext, &self.ext);
        keep(&mut form.regex, &self.regex);
        keep(&mut form.categories, &self.categories);
        keep(&mut form.size, &self.size);
        keep(&mut form.modified, &self.modified);
        form
    }
}

/// A value that holds a space or a `|` is quoted so it stays one word.
fn quoted(value: &str) -> String {
    if value.contains(|c: char| c.is_whitespace() || c == '|') {
        format!("\"{value}\"")
    } else {
        value.to_owned()
    }
}

/// `>=a`, `<=b` or `a..b` as a size range; other comparisons stay text.
fn size_range(value: &str) -> Option<(Bound, Bound)> {
    if let Some(min) = value.strip_prefix(">=") {
        Some((Bound::parse(min)?, Bound::empty()))
    } else if let Some(max) = value.strip_prefix("<=") {
        Some((Bound::empty(), Bound::parse(max)?))
    } else {
        let (min, max) = value.split_once("..")?;
        Some((Bound::parse(min)?, Bound::parse(max)?))
    }
}

/// `>=d`, `<=d` or `d..d` with whole `YYYY-MM-DD` dates; other forms stay text.
fn date_range(value: &str) -> Option<Dates> {
    let date = |text: &str| -> Option<NaiveDate> {
        (text.len() == 10).then_some(())?;
        text.parse().ok()
    };
    if let Some(from) = value.strip_prefix(">=") {
        Some((Some(date(from)?), None))
    } else if let Some(to) = value.strip_prefix("<=") {
        Some((None, Some(date(to)?)))
    } else {
        let (from, to) = value.split_once("..")?;
        Some((Some(date(from)?), Some(date(to)?)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Bound, Field, Filters, Unit};
    use ve_core::Category;

    #[test]
    fn fields_round_trip_in_canonical_order() {
        let text = "regex:^a dm:2025-01-01..2025-02-01 size:>=1.5gb type:video|type:audio ext:mp4;mkv holiday";
        let form = Filters::read(text);
        assert_eq!(form.name.value, "holiday");
        assert_eq!(form.ext.value, "mp4;mkv");
        assert_eq!(form.categories.value, vec![Category::Video, Category::Audio]);
        assert_eq!(
            form.size.value.0,
            Bound {
                amount: "1.5".into(),
                unit: Unit::GB
            }
        );
        assert_eq!(form.active(), 5);
        assert_eq!(
            form.write(),
            "holiday ext:mp4;mkv type:video|type:audio size:>=1.5gb dm:2025-01-01..2025-02-01 regex:^a"
        );
    }

    #[test]
    fn open_ended_dates_round_trip() {
        for text in ["dm:>=2025-03-04", "dm:<=2025-03-04"] {
            assert_eq!(Filters::read(text).write(), text);
        }
    }

    #[test]
    fn clauses_the_form_cannot_show_stay_verbatim_in_name() {
        let text = r#"!*.tmp ext:mp4|type:video size:>1gb "a b" ext:jpg ext:png"#;
        let form = Filters::read(text);
        // A negation, a mixed OR, a strict comparison and the second ext: are left as typed.
        assert_eq!(form.name.value, r#"!*.tmp ext:mp4|type:video size:>1gb "a b" ext:png"#);
        assert_eq!(form.ext.value, "jpg");
        assert!(form.name_has_query_syntax());
        assert_eq!(form.write(), r#"!*.tmp ext:mp4|type:video size:>1gb "a b" ext:png ext:jpg"#);
    }

    #[test]
    fn unticked_or_empty_fields_write_nothing() {
        let mut form = Filters::read("ext:mp4 size:1kb..2kb");
        form.ext.on = false;
        form.size.value.1.amount.clear();
        assert_eq!(form.write(), "size:>=1kb");
        form.size.value.0.amount = "x".into();
        assert_eq!(form.write(), "");
        assert_eq!(form.active(), 0);
    }

    #[test]
    fn values_with_spaces_are_quoted_and_read_back() {
        let mut form = Filters::read("");
        form.regex = Field {
            on: true,
            value: "a b".into(),
        };
        let text = form.write();
        assert_eq!(text, r#"regex:"a b""#);
        assert_eq!(Filters::read(&text).regex.value, "a b");
    }

    #[test]
    fn reset_removes_only_what_the_panel_wrote() {
        let form = Filters::read(r#""/srv/a/*" ext:mp4 holiday size:>=1gb !tmp regex:^a"#);
        assert_eq!(form.reset_text(), r#""/srv/a/*" holiday !tmp"#);
        assert_eq!(Filters::read("ext:rs").reset_text(), "");
    }
}
