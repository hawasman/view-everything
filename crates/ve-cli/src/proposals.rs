//! `ve proposals`: the person's answer to agents' Proposals. It lists them, applies one after
//! checking each row against the Index again and asking, or dismisses one. Proposals are held
//! by the running app; this asks it over its socket (see [`ve_engine::proposals`]).

use chrono::TimeZone;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use ve_engine::format;
use ve_engine::proposals::{Change, Check, Proposal, Row};
use ve_engine::socket::{self, Client};

pub const USAGE: &str = "\
Usage:
  ve proposals                 Agents' Proposals, newest first, and where each stands
  ve proposals --apply <ID>    Check a pending Proposal again, show what moves to the Trash (or,
                               for a Cleanup Plan, what Clean removes), ask, then do it
  ve proposals --dismiss <ID>  Dismiss a pending Proposal: nothing changes

An agent makes a Proposal with `ve mcp serve`: a list of Entries to move to the Trash
(files.propose_trash), or a Cleanup Plan of Cleanables the Cleaner found (files.propose_cleanup),
with its reason. It changes nothing until you apply it here, and lapses unanswered after 24 hours.
Applying leaves out each row that changed or vanished since it was proposed (or, for a Cleanup
Plan, is no longer a Cleanable or became Admin only), and says so. Clean removes permanently,
bypassing the Trash. Proposals are held by the running app.";

pub fn main(args: &[String]) -> ExitCode {
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => list(&mut io::stdout().lock()),
        ["--apply", id] => id_of(id).and_then(|id| apply(id, &mut io::stdin().lock(), &mut io::stdout().lock())),
        ["--dismiss", id] => id_of(id).and_then(|id| dismiss(id, &mut io::stdout().lock())),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("ve: unknown proposals command\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ve: {e}");
            ExitCode::from(2)
        }
    }
}

fn id_of(text: &str) -> Result<u64, String> {
    text.parse()
        .map_err(|_| format!("{text} is not a Proposal id (`ve proposals` lists them)"))
}

/// Connects to the running app, or says why not.
fn connect() -> Result<Client, String> {
    let path = socket::path().ok_or("cannot work out where the app socket is")?;
    Client::connect(&path).map_err(|e| {
        if e.is_not_running() {
            "the app is not running; Proposals are held by the running app".to_owned()
        } else {
            format!("cannot ask the app: {e}")
        }
    })
}

/// Calls `method` on the running app and reads its result as `T`.
fn call<T: serde::de::DeserializeOwned>(client: &mut Client, method: &str, params: Value) -> Result<T, String> {
    let result = client.call(method, params).map_err(|e| e.to_string())?;
    serde_json::from_value(result).map_err(|e| format!("unreadable answer from the app: {e}"))
}

/// Unix seconds as local time, e.g. `2026-11-13 10:05`.
fn time(at: i64) -> String {
    chrono::Local
        .timestamp_opt(at, 0)
        .single()
        .map_or_else(|| at.to_string(), |t| t.format("%Y-%m-%d %H:%M").to_string())
}

/// "3 items", "1 item".
fn items(n: usize) -> String {
    format::counted(n as u64, "item")
}

/// "3 Cleanables", "1 Cleanable".
fn cleanables(n: usize) -> String {
    format::counted(n as u64, "Cleanable")
}

/// One row of what applying changes, as shown before asking.
fn row_line(row: &Row) -> String {
    let size = format::size(row.on_disk_size);
    match (&row.rule, &row.command) {
        (Some(rule), Some(command)) => format!("  {}  (runs `{command}` there; about {size}; {rule})", shown(&row.path)),
        (Some(rule), None) => format!("  {}  ({size}; {rule})", shown(&row.path)),
        _ => format!("  {}  ({size})", shown(&row.path)),
    }
}

/// `path` for the terminal: a control character in a file name (a newline, an escape
/// sequence) is shown escaped, so a name cannot fake or hide lines of what will move.
fn shown(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_control() {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn list(out: &mut impl Write) -> Result<(), String> {
    let proposals: Vec<Proposal> = call(&mut connect()?, "proposals.list", Value::Null)?;
    let write = |out: &mut dyn Write| -> io::Result<()> {
        if proposals.is_empty() {
            return writeln!(out, "No Proposals.");
        }
        writeln!(out, "ID\tSTATUS\tAGENT\tITEMS\tSIZE\tSUBMITTED\tCHANGE\tREASON")?;
        for p in &proposals {
            let change = match p.change {
                Change::Trash => "Trash",
                Change::Clean => "Clean",
            };
            writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}\t{change}\t{}",
                p.id,
                p.status.name(),
                p.agent,
                p.rows.len(),
                format::size(p.on_disk_size()),
                time(p.submitted_at),
                p.reason
            )?;
        }
        out.flush()
    };
    write(out).map_err(|e| e.to_string())
}

/// Checks Proposal `id` again, shows what applying it changes and leaves out, asks on `input`,
/// and applies it once the answer is yes.
fn apply(id: u64, input: &mut impl BufRead, out: &mut impl Write) -> Result<(), String> {
    let mut client = connect()?;
    let Check { proposal, keep, dropped } = call(&mut client, "proposals.check", json!({ "id": id }))?;
    let clean = proposal.change == Change::Clean;
    let io = |e: io::Error| e.to_string();
    writeln!(out, "Proposal {id} from {}: {}", proposal.agent, proposal.reason).map_err(io)?;
    let count = |n| if clean { cleanables(n) } else { items(n) };
    if !dropped.is_empty() {
        writeln!(out, "Left out, {}:", count(dropped.len())).map_err(io)?;
        for d in &dropped {
            writeln!(out, "  {}: {}", shown(&d.path), d.why.text()).map_err(io)?;
        }
    }
    let paths: Vec<PathBuf> = keep.iter().map(|r| r.path.clone()).collect();
    if keep.is_empty() {
        let nothing = if clean {
            "Nothing is left to Clean."
        } else {
            "Nothing is left to move to the Trash."
        };
        writeln!(out, "{nothing}").map_err(io)?;
    } else {
        let total = format::size(keep.iter().map(|r| r.on_disk_size).sum());
        if clean {
            writeln!(out, "To Clean, {}, {total} on disk:", cleanables(keep.len())).map_err(io)?;
        } else {
            writeln!(out, "To move to the Trash, {}, {total} on disk:", items(keep.len())).map_err(io)?;
        }
        for row in &keep {
            writeln!(out, "{}", row_line(row)).map_err(io)?;
        }
        if clean {
            writeln!(out, "Clean removes them permanently, bypassing the Trash: they cannot be restored.").map_err(io)?;
            write!(out, "Clean {}? [y/N] ", cleanables(keep.len())).map_err(io)?;
        } else {
            writeln!(
                out,
                "They can be restored from the Trash, and keep using space until the Trash is emptied."
            )
            .map_err(io)?;
            write!(out, "Move {} to the Trash? [y/N] ", items(keep.len())).map_err(io)?;
        }
        out.flush().map_err(io)?;
        let mut answer = String::new();
        input.read_line(&mut answer).map_err(io)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            let nothing = if clean { "Nothing was cleaned" } else { "Nothing moved" };
            writeln!(out, "{nothing}; Proposal {id} is still pending.").map_err(io)?;
            return Ok(());
        }
    }
    let applied: Proposal = call(&mut client, "proposals.apply", json!({ "id": id, "paths": paths }))?;
    let outcome = applied.outcome.unwrap_or_default();
    if !outcome.trashed.is_empty() {
        writeln!(out, "Moved {} to the Trash.", items(outcome.trashed.len())).map_err(io)?;
    }
    if !outcome.cleaned.is_empty() {
        writeln!(out, "Cleaned {}.", cleanables(outcome.cleaned.len())).map_err(io)?;
    }
    // Rows that changed between the check and the change.
    for d in outcome.dropped.iter().filter(|d| !dropped.contains(d)) {
        writeln!(out, "Left out {}: {}", shown(&d.path), d.why.text()).map_err(io)?;
    }
    let failed = if clean { "Could not clean" } else { "Could not move" };
    for f in &outcome.failed {
        writeln!(out, "{failed} {}: {}", shown(&f.path), f.error).map_err(io)?;
    }
    if outcome.trashed.is_empty() && outcome.cleaned.is_empty() {
        let nothing = if clean { "nothing was cleaned" } else { "nothing moved" };
        writeln!(out, "Proposal {id} is applied; {nothing}.").map_err(io)?;
    } else {
        writeln!(out, "Proposal {id} is applied.").map_err(io)?;
    }
    if outcome.failed.is_empty() {
        Ok(())
    } else if clean {
        Err(format!("{} could not be cleaned", cleanables(outcome.failed.len())))
    } else {
        Err(format!("{} could not be moved", items(outcome.failed.len())))
    }
}

fn dismiss(id: u64, out: &mut impl Write) -> Result<(), String> {
    let dismissed: Proposal = call(&mut connect()?, "proposals.dismiss", json!({ "id": id }))?;
    writeln!(out, "Dismissed Proposal {id} from {}: nothing moved.", dismissed.agent).map_err(|e| e.to_string())
}
