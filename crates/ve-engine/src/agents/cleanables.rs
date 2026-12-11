//! `files.cleanables`, the Files tool that lists the Cleanables the Cleaner holds now, the
//! user's own first and then the Admin only ones, each largest first, with at most
//! [`MAX_LIMIT`](super::MAX_LIMIT) rows and a cursor for the next. It answers from the running
//! app's Cleaner alone: a saved Index file holds no Cleanables. An agent proposes the ones it
//! picks as a Cleanup Plan with `files.propose_cleanup`.

use super::{Page, cursor_schema, limit_schema};
use crate::Engine;
use crate::cleaner::{self, rules::Cleanable};
use serde::Deserialize;
use serde_json::{Value, json};

/// The name an agent calls it by.
pub const NAME: &str = "files.cleanables";

/// What it answers, for the agent.
pub const DESCRIPTION: &str = "The Cleanables the Cleaner found by its Cleanup Rules (temporary files, caches, build \
     artefacts), each with its rule, path, On-disk Size and, for a rule that runs a tool's own command, that exact command \
     (its size then an estimate). The user's own come first, then the admin_only ones, which Clean never touches: only the \
     user removes those, by the Cleaner's admin step. pre_ticked says the Cleaner would tick it by default, being old \
     enough. While looking is true the Cleaner has no answer yet: call again shortly. Answers one page of rows and a \
     cursor. Read-only; files.propose_cleanup proposes some as a Cleanup Plan.";

/// The JSON Schema of its arguments.
pub fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "limit": limit_schema(), "cursor": cursor_schema() },
        "additionalProperties": false
    })
}

/// Its arguments, as the agent sent them.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Args {
    limit: Option<u64>,
    cursor: Option<String>,
}

/// `list` largest first, then by path.
fn largest_first(list: &[Cleanable]) -> Vec<&Cleanable> {
    let mut list: Vec<&Cleanable> = list.iter().collect();
    list.sort_by(|a, b| b.on_disk.cmp(&a.on_disk).then_with(|| a.path.cmp(&b.path)));
    list
}

/// Answers `files.cleanables` with `arguments` from `engine`'s Cleaner.
pub(super) fn answer(engine: &Engine, arguments: Value) -> Result<Value, super::Refusal> {
    let Args { limit, cursor } = super::arguments(NAME, arguments)?;
    let page = Page::parse(NAME, limit, cursor.as_deref())?;
    // Looks again only if the Index or the rules changed since the last look.
    cleaner::refresh(&engine.shared);
    let found = engine.cleanables();
    let ages = engine.shared.cleaner.ages();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(i64::MAX);
    let rows: Vec<(&Cleanable, bool)> = largest_first(&found.own)
        .into_iter()
        .map(|c| (c, false))
        .chain(largest_first(&found.admin).into_iter().map(|c| (c, true)))
        .collect();
    let row = |(c, admin_only): (&Cleanable, bool)| {
        let command = c.rule.is_command().then(|| c.rule.argv_text());
        json!({
            "rule": c.rule.name,
            "group": c.rule.group.title(),
            "path": c.path.to_string_lossy(),
            "on_disk_size": c.on_disk,
            "estimated": command.is_some(),
            "command": command,
            "newest_modified_ns": (c.newest > 0).then_some(c.newest),
            "pre_ticked": c.pre_ticked(now, ages.temp_days, ages.build_days),
            "admin_only": admin_only,
        })
    };
    Ok(page.answer(
        rows.into_iter(),
        row,
        json!({
            "looking": engine.shared.cleaner.looking(),
            "own": found.own.len(),
            "admin_only": found.admin.len(),
            "own_on_disk_size": found.own.iter().map(|c| c.on_disk).sum::<u64>(),
        }),
    ))
}
