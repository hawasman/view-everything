//! The window's commands (#122): one list for the window's own rail and keys and for `ve ui`
//! over the engine socket ([`crate::socket`], method `ui`). A command opens a page, sets the
//! Query, selects an Entry, Location, Task or process into the Inspector, moves the Moment, or
//! asks for the window's [`Status`]. None changes data: Clean, Trash, Empty Trash, Forget and
//! Sync are not commands, so nothing reaching the window this way can do them.

use crate::timeline::Moment;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

/// A page of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview,
    Browse,
    Cleaner,
    Duplicates,
    /// The system at the Moment: CPU, memory, disks.
    Performance,
    /// Each network interface's throughput at the Moment.
    Network,
    Apps,
    /// Tasks and Locations, from the rail's Work block.
    Work,
    Settings,
}

impl Page {
    /// Every page, in the rail's order.
    pub const ALL: [Page; 9] = [
        Page::Overview,
        Page::Browse,
        Page::Cleaner,
        Page::Duplicates,
        Page::Performance,
        Page::Network,
        Page::Apps,
        Page::Work,
        Page::Settings,
    ];

    /// Its name in commands and in the status, e.g. `browse`.
    pub fn name(self) -> &'static str {
        match self {
            Page::Overview => "overview",
            Page::Browse => "browse",
            Page::Cleaner => "cleaner",
            Page::Duplicates => "duplicates",
            Page::Performance => "performance",
            Page::Network => "network",
            Page::Apps => "apps",
            Page::Work => "work",
            Page::Settings => "settings",
        }
    }

    /// The page called `name`, in any case.
    pub fn from_name(name: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|page| page.name().eq_ignore_ascii_case(name))
    }

    /// The key that opens it with Ctrl (Cmd on macOS), if one does.
    pub fn key(self) -> Option<&'static str> {
        match self {
            Page::Overview => Some("1"),
            Page::Browse => Some("2"),
            Page::Work => Some("3"),
            _ => None,
        }
    }
}

/// What `select` puts in the Inspector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The Entry at this path, shown in Browse.
    Entry(PathBuf),
    /// A Location by its name, mount path or identity, shown on Work.
    Location(String),
    /// A Task by its id, shown on Work.
    Task(u64),
    /// A running process by its PID, shown on Performance.
    Process(u32),
    /// A Program by its executable's path (or the Process's name), shown on Network.
    Program(String),
}

/// A Span (CONTEXT.md): a stretch of time, `from` to `to` inclusive, in Unix seconds. Network
/// totals Traffic over it; other Modules ignore it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub from: i64,
    pub to: i64,
}

impl Span {
    /// The Span between two times, in either order.
    pub fn between(a: i64, b: i64) -> Span {
        Span {
            from: a.min(b),
            to: a.max(b),
        }
    }
}

/// A window command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Open(Page),
    /// Replaces the Query's text; empty clears it.
    Query(String),
    Select(Target),
    Moment(Moment),
    /// Sets the Span Network totals Traffic over; `None` clears it.
    Span(Option<Span>),
    /// Changes nothing; the answer is the status.
    Status,
}

/// A command as `ve ui commands` lists it.
pub struct Spec {
    pub name: &'static str,
    pub args: &'static str,
    pub about: &'static str,
}

/// Every command, in the order `ve ui commands` lists them. [`Command::parse`] takes exactly
/// these names.
pub const COMMANDS: &[Spec] = &[
    Spec {
        name: "open",
        args: "<PAGE>",
        about: "Opens a page (the pages are listed below)",
    },
    Spec {
        name: "query",
        args: "[TEXT]...",
        about: "Sets the Query; no text clears it",
    },
    Spec {
        name: "select",
        args: "entry <PATH> | location <NAME> | task <ID> | process <PID> | program <PATH>",
        about: "Shows an Entry (in Browse), a Location or Task (on Work), a process (on Performance) or a Program (on Network) in the Inspector",
    },
    Spec {
        name: "moment",
        args: "live | <UNIX SECONDS> | <RFC 3339 TIME>",
        about: "Moves the Moment the window shows",
    },
    Spec {
        name: "span",
        args: "<FROM> <TO> | clear",
        about: "Sets the Span Network totals Traffic over (Unix seconds or RFC 3339 times), or clears it",
    },
    Spec {
        name: "status",
        args: "",
        about: "Prints the page, Query, selection, Moment, open dialogs and errors as JSON",
    },
];

impl Command {
    /// Reads command `name` with its arguments, as `ve ui` takes them.
    pub fn parse(name: &str, args: &[String]) -> Result<Command, String> {
        match name {
            "open" => {
                let page = one(name, args, "a page")?;
                Page::from_name(page)
                    .map(Command::Open)
                    .ok_or_else(|| format!("no page `{page}`; pages: {}", page_names()))
            }
            "query" => Ok(Command::Query(args.join(" "))),
            "select" => Target::parse(args).map(Command::Select),
            "moment" => parse_moment(one(name, args, "`live` or a time")?).map(Command::Moment),
            "span" => match args {
                [clear] if clear.eq_ignore_ascii_case("clear") => Ok(Command::Span(None)),
                [from, to] => Ok(Command::Span(Some(Span::between(parse_time(from)?, parse_time(to)?)))),
                _ => Err("`span` takes two times (Unix seconds or RFC 3339), or `clear`".into()),
            },
            "status" if args.is_empty() => Ok(Command::Status),
            "status" => Err("`status` takes no arguments".into()),
            other => Err(format!("unknown ui command `{other}` (`ve ui commands` lists them)")),
        }
    }
}

impl Target {
    fn parse(args: &[String]) -> Result<Target, String> {
        let (kind, which) = match args {
            [kind, rest @ ..] if !rest.is_empty() => (kind.as_str(), rest.join(" ")),
            _ => {
                return Err(
                    "`select` takes what and which: entry <PATH>, location <NAME>, task <ID>, process <PID> or program <PATH>".into(),
                );
            }
        };
        match kind {
            "entry" => Ok(Target::Entry(PathBuf::from(which))),
            "location" => Ok(Target::Location(which)),
            "task" => which.parse().map(Target::Task).map_err(|_| format!("`{which}` is not a Task id")),
            "process" => which.parse().map(Target::Process).map_err(|_| format!("`{which}` is not a PID")),
            "program" => Ok(Target::Program(which)),
            other => Err(format!("cannot select a `{other}`: entry, location, task, process or program")),
        }
    }
}

/// The single argument of command `name`.
fn one<'a>(name: &str, args: &'a [String], what: &str) -> Result<&'a str, String> {
    match args {
        [arg] => Ok(arg.as_str()),
        _ => Err(format!("`{name}` takes one argument: {what}")),
    }
}

/// `live`, Unix seconds, or an RFC 3339 time such as `2026-11-14T09:30:00+01:00`.
fn parse_moment(text: &str) -> Result<Moment, String> {
    if text.eq_ignore_ascii_case("live") {
        return Ok(Moment::Live);
    }
    parse_time(text)
        .map(Moment::At)
        .map_err(|_| format!("`{text}` is not `live`, Unix seconds or an RFC 3339 time"))
}

/// Unix seconds, or an RFC 3339 time.
fn parse_time(text: &str) -> Result<i64, String> {
    if let Ok(seconds) = text.parse::<i64>() {
        return Ok(seconds);
    }
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|time| time.timestamp())
        .map_err(|_| format!("`{text}` is not Unix seconds or an RFC 3339 time"))
}

fn page_names() -> String {
    Page::ALL.map(Page::name).join(", ")
}

/// The commands with their arguments, as `ve ui commands` prints them.
pub fn describe() -> String {
    let mut text = String::new();
    for spec in COMMANDS {
        let usage = if spec.args.is_empty() {
            spec.name.to_owned()
        } else {
            format!("{} {}", spec.name, spec.args)
        };
        text.push_str(&format!("{usage}\n    {}\n", spec.about));
    }
    let pages: Vec<String> = Page::ALL
        .into_iter()
        .map(|page| match page.key() {
            Some(key) => format!("{} (Ctrl+{key})", page.name()),
            None => page.name().to_owned(),
        })
        .collect();
    text.push_str(&format!("\nPages: {}. Ctrl is Cmd on macOS.\n", pages.join(", ")));
    text
}

/// What the Inspector shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// `Entry`, `Location`, `Task`, `Process`, `Duplicates`, `App` or `Startup item`.
    pub kind: &'static str,
    /// The Entry's path, the Location's identity, the Task's id, the PID, or the item's key.
    pub id: String,
    /// What the window calls it; empty where it names it by `id`.
    pub name: String,
}

/// The window as `ve ui status` reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub page: Page,
    pub query: String,
    pub selection: Option<Selection>,
    /// How many Entries the Browse list selects.
    pub selected_entries: usize,
    pub moment: Moment,
    /// The Span Network totals Traffic over, if one is set.
    pub span: Option<Span>,
    /// The titles of the open dialogs.
    pub dialogs: Vec<String>,
    /// The problems the status strip shows, the Query's error among them.
    pub errors: Vec<String>,
}

impl Status {
    pub fn to_json(&self) -> Value {
        let moment = match self.moment {
            Moment::Live => json!("live"),
            Moment::At(seconds) => json!(seconds),
        };
        json!({
            "page": self.page.name(),
            "query": self.query,
            "selection": self.selection.as_ref().map(|s| json!({ "kind": s.kind, "id": s.id, "name": s.name })),
            "selected_entries": self.selected_entries,
            "moment": moment,
            "span": self.span.map(|s| json!({ "from": s.from, "to": s.to })),
            "dialogs": self.dialogs,
            "errors": self.errors,
        })
    }
}

/// The open window's side of `ui`: runs a command, then answers with the window's status, or
/// says why it could not.
pub type Handler = Arc<dyn Fn(Command) -> Result<Status, String> + Send + Sync>;

/// The answer when no window is open, only the tray.
pub const NO_WINDOW: &str = "no window is open (the app runs in the tray); open it from the tray, then try again";

/// A handler for a host with no window to drive: every command is refused with [`NO_WINDOW`].
pub fn no_window() -> Handler {
    Arc::new(|_| Err(NO_WINDOW.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<Command, String> {
        let args: Vec<String> = words[1..].iter().map(|w| w.to_string()).collect();
        Command::parse(words[0], &args)
    }

    #[test]
    fn reads_each_command() {
        assert_eq!(parse(&["open", "Browse"]), Ok(Command::Open(Page::Browse)));
        assert_eq!(parse(&["query", "ext:pdf", "big"]), Ok(Command::Query("ext:pdf big".into())));
        assert_eq!(parse(&["query"]), Ok(Command::Query(String::new())));
        assert_eq!(
            parse(&["select", "entry", "/home/a b"]),
            Ok(Command::Select(Target::Entry(PathBuf::from("/home/a b"))))
        );
        assert_eq!(
            parse(&["select", "location", "Data"]),
            Ok(Command::Select(Target::Location("Data".into())))
        );
        assert_eq!(parse(&["select", "task", "7"]), Ok(Command::Select(Target::Task(7))));
        assert_eq!(parse(&["select", "process", "42"]), Ok(Command::Select(Target::Process(42))));
        assert_eq!(parse(&["moment", "live"]), Ok(Command::Moment(Moment::Live)));
        assert_eq!(parse(&["moment", "1700000000"]), Ok(Command::Moment(Moment::At(1_700_000_000))));
        assert_eq!(
            parse(&["moment", "2023-11-14T22:13:20Z"]),
            Ok(Command::Moment(Moment::At(1_700_000_000)))
        );
        assert_eq!(parse(&["status"]), Ok(Command::Status));
        assert_eq!(
            parse(&["select", "program", "/usr/bin/steam"]),
            Ok(Command::Select(Target::Program("/usr/bin/steam".into())))
        );
        assert_eq!(
            parse(&["span", "200", "100"]),
            Ok(Command::Span(Some(Span { from: 100, to: 200 }))),
            "either order"
        );
        assert_eq!(
            parse(&["span", "2023-11-14T22:13:20Z", "1700000060"]),
            Ok(Command::Span(Some(Span::between(1_700_000_000, 1_700_000_060))))
        );
        assert_eq!(parse(&["span", "clear"]), Ok(Command::Span(None)));
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        assert!(parse(&["open", "trash"]).unwrap_err().contains("pages: overview, browse"));
        assert!(parse(&["open"]).is_err());
        assert!(parse(&["select", "task", "x"]).is_err());
        assert!(parse(&["select", "entry"]).is_err());
        assert!(parse(&["moment", "yesterday"]).is_err());
        assert!(parse(&["status", "now"]).is_err());
        assert!(parse(&["span", "100"]).is_err());
        assert!(parse(&["span", "live", "100"]).is_err());
    }

    #[test]
    fn nothing_that_changes_data_is_a_command() {
        for name in ["clean", "trash", "empty-trash", "forget", "sync", "delete"] {
            assert!(parse(&[name]).unwrap_err().contains("unknown ui command"), "{name}");
        }
    }

    #[test]
    fn the_list_names_every_command_and_page() {
        let samples: [&[&str]; 6] = [
            &["open", "work"],
            &["query"],
            &["select", "task", "1"],
            &["moment", "live"],
            &["span", "clear"],
            &["status"],
        ];
        assert_eq!(COMMANDS.len(), samples.len());
        for (spec, sample) in COMMANDS.iter().zip(samples) {
            assert_eq!(spec.name, sample[0]);
            assert!(parse(sample).is_ok(), "{}", spec.name);
        }
        let text = describe();
        for page in Page::ALL {
            assert_eq!(Page::from_name(page.name()), Some(page));
            assert!(text.contains(page.name()), "{text}");
        }
        assert!(text.contains("overview (Ctrl+1)"), "{text}");
        assert!(text.contains("select entry <PATH>"), "{text}");
    }

    #[test]
    fn status_as_json() {
        let status = Status {
            page: Page::Browse,
            query: "ext:pdf".into(),
            selection: Some(Selection {
                kind: "Entry",
                id: "/a/b.pdf".into(),
                name: "b.pdf".into(),
            }),
            selected_entries: 1,
            moment: Moment::At(5),
            span: Some(Span { from: 1, to: 4 }),
            dialogs: vec!["Saved Queries".into()],
            errors: Vec::new(),
        };
        assert_eq!(
            status.to_json(),
            json!({
                "page": "browse",
                "query": "ext:pdf",
                "selection": { "kind": "Entry", "id": "/a/b.pdf", "name": "b.pdf" },
                "selected_entries": 1,
                "moment": 5,
                "span": { "from": 1, "to": 4 },
                "dialogs": ["Saved Queries"],
                "errors": [],
            })
        );
    }
}
