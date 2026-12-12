//! What the Inspector shows, whatever the page.

use ve_core::EntryId;

/// What the Inspector shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inspected {
    Entry(EntryId),
    /// A Volume's or Remote's identity, as `locations::Row` carries it.
    Location(String),
    /// A Task's id.
    Task(u64),
    /// A group of Duplicates, by its first copy.
    Duplicates(EntryId),
    /// An installed program, by its key (`ve_engine::apps::App::key`).
    App(String),
    /// A running or past process, by its PID and start time.
    Process(ve_engine::perf::ProcessId),
    /// A startup item, by its key (`ve_engine::apps::StartupItem::key`).
    Startup(String),
}
