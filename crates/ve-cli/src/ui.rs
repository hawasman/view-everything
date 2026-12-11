//! `ve ui`: drives the running app's window over its socket (see [`ve_engine::ui`]). It opens a
//! page, sets the Query, selects an Entry, Location, Task or process into the Inspector, moves the
//! Moment, and prints the window's status. Nothing it does changes data.

use serde_json::{Value, json};
use std::process::ExitCode;
use ve_engine::socket::{self, Client};
use ve_engine::ui::{self, Command, Target};

pub const USAGE: &str = "\
Usage:
  ve ui <COMMAND> [ARGS]...   Runs a command in the open window of the running app
  ve ui status                The window's page, Query, selection, Moment, open dialogs and errors as JSON
  ve ui commands              The commands and their arguments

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
