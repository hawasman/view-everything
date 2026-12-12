//! `ve ui`: drives the running app's window over its socket (see [`ve_engine::ui`]). It opens a
//! page, sets the Query, selects an Entry, Location, Task or process into the Inspector, moves the
//! Moment, and prints the window's status. Nothing it does changes data except `fixture-traffic`,
//! which only an app the UI sandbox started answers.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use ve_engine::socket::{self, Client};
use ve_engine::ui::{self, Command, Target};

pub const USAGE: &str = "\
Usage:
  ve ui <COMMAND> [ARGS]...   Runs a command in the open window of the running app
  ve ui status                The window's page, Query, selection, Moment, open dialogs and errors as JSON
  ve ui commands              The commands and their arguments
  ve ui fixture-traffic DIR   Writes a day of fixture Traffic (a spike, a new Program, a new
                              Destination) into the running app's Timeline, or into Timeline
                              folder DIR when no app runs, for the UI sandbox and tests

The window must be open: with the app only in the tray, or not running, a command fails and says
so. Commands only change what the window shows; none cleans, trashes, forgets or syncs.";

pub fn main(args: &[String]) -> ExitCode {
    let Some((name, args)) = args.split_first() else {
        eprintln!("ve: missing ui command\n\n{USAGE}");
        return ExitCode::from(2);
    };
    match name.as_str() {
        "-h" | "--help" | "help" => {
            println!("{USAGE}\n\nCommands:\n\n{}", ui::describe());
            return ExitCode::SUCCESS;
        }
        "commands" => {
            print!("{}", ui::describe());
            return ExitCode::SUCCESS;
        }
        "fixture-traffic" => return fixture_traffic(args),
        _ => {}
    }
    let command = match Command::parse(name, args) {
        Ok(command) => command,
        Err(e) => {
            eprintln!("ve: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(name, args, &command) {
        Ok(status) => {
            if command == Command::Status {
                println!("{}", serde_json::to_string_pretty(&status).unwrap_or_default());
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ve: {e}");
            ExitCode::from(2)
        }
    }
}

/// Sends `command` to the running app's window and returns its status after it.
fn run(name: &str, args: &[String], command: &Command) -> Result<Value, String> {
    // The app resolves paths from its own working folder, so a relative path is made absolute here.
    let args = match command {
        Command::Select(Target::Entry(path)) if !path.has_root() => {
            let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
            vec!["entry".to_owned(), path.to_string_lossy().into_owned()]
        }
        _ => args.to_vec(),
    };
    let path = socket::path().ok_or("cannot work out where the app socket is")?;
    let mut client = Client::connect(&path).map_err(|e| {
        if e.is_not_running() {
            "the app is not running; start View Everything and keep its window open".to_owned()
        } else {
            format!("cannot ask the app: {e}")
        }
    })?;
    let status = client.call("ui", json!({ "command": name, "args": args }));
    status.map_err(|e| e.to_string())
}

/// `ve ui fixture-traffic DIR`: the sandbox's way to give Network a Timeline with marks
/// (`ve_engine::net::fixture`). A running app is asked to write it into its own Timeline, so it
/// folds its marks again; with none running it is written into Timeline folder DIR, where the
/// app's first read of the marks finds it.
fn fixture_traffic(args: &[String]) -> ExitCode {
    let [dir] = args else {
        eprintln!("ve: `fixture-traffic` takes one argument: the Timeline folder\n\n{USAGE}");
        return ExitCode::from(2);
    };
    let logs = match socket::path().map(|path| Client::connect(&path)) {
        Some(Ok(mut client)) => client.call("fixture-traffic", Value::Null).map_err(|e| e.to_string()).map(|logs| {
            logs.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        }),
        Some(Err(e)) if !e.is_not_running() => Err(format!("cannot ask the app: {e}")),
        _ => {
            let now = chrono::Utc::now().timestamp();
            ve_engine::net::fixture::write(Path::new(dir), now).map_err(|e| format!("cannot write fixture Traffic to {dir}: {e}"))
        }
    };
    match logs {
        Ok(logs) => {
            for log in logs {
                println!("{}", log.display());
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ve: {e}");
            ExitCode::from(1)
        }
    }
}
