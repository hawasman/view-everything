//! `ve ui` run as a binary against a running engine socket. The window's side is a test double
//! that records each command and keeps a status, so no display is needed: `ve` drives it through
//! the socket as it drives the app's window, reads its status as JSON, and fails with a clear
//! message when no window is open and when no app runs.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use ve_core::CategoryMap;
use ve_engine::socket::{self, Claim};
use ve_engine::timeline::Moment;
use ve_engine::ui::{self, Page, Selection, Status, Target};
use ve_engine::{Config, Engine};

/// `ve` with `args`, its socket at `socket` and its data and config folders in `home`.
fn ve(args: &[&str], socket: &Path, home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ve"))
        .args(args)
        .env(socket::PATH_ENV, socket)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Where test `name`'s socket goes: a folder in `home`, or a named pipe on Windows.
fn socket_path(home: &Path, name: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!(r"\\.\pipe\view-everything-test-{}-ui-{name}", std::process::id()))
    } else {
        home.join(name).join("engine.sock")
    }
}

/// An engine with no Locations, serving its socket at `path` with `window` as the window's side.
fn host(path: &Path, window: ui::Handler) {
    let engine = Engine::start(
        Config {
            index_path: None,
            mounted: Vec::new(),
            volumes: Vec::new(),
            remotes: Vec::new(),
            intervals: Default::default(),
            categories: CategoryMap::builtin(),
            live_helper: false,
        },
        Arc::new(|| {}),
    );
    let Claim::Host(listener) = socket::claim(path).unwrap() else {
        panic!("nothing else listens there")
    };
    socket::serve(listener, Arc::new(engine), Arc::new(|_| {}), window);
}

/// The window as a test double: it records each command in `seen`, follows it in its status,
/// and knows only Task 7.
fn window(seen: Arc<Mutex<Vec<ui::Command>>>) -> ui::Handler {
    let status = Mutex::new(Status {
        page: Page::Overview,
        query: String::new(),
        selection: None,
        selected_entries: 0,
        moment: Moment::Live,
        span: None,
        dialogs: Vec::new(),
        errors: Vec::new(),
    });
    Arc::new(move |command: ui::Command| -> Result<Status, String> {
        seen.lock().unwrap().push(command.clone());
        let mut status = status.lock().unwrap();
        match command {
            ui::Command::Open(page) => status.page = page,
            ui::Command::Query(text) => status.query = text,
            ui::Command::Select(Target::Task(7)) => {
                status.page = Page::Work;
                status.selection = Some(Selection {
                    kind: "Task",
                    id: "7".into(),
                    name: "Sync Data".into(),
                });
            }
            ui::Command::Select(target) => return Err(format!("nothing to select for {target:?}")),
            ui::Command::Moment(moment) => status.moment = moment,
            ui::Command::Span(span) => status.span = span,
            ui::Command::Status => {}
        }
        Ok(status.clone())
    })
}

#[test]
fn drives_the_open_window_through_the_socket() {
    let home = tempfile::tempdir().unwrap();
    let path = socket_path(home.path(), "open");
    let seen = Arc::new(Mutex::new(Vec::new()));
    host(&path, window(seen.clone()));

    let commands: [&[&str]; 4] = [
        &["ui", "open", "browse"],
        &["ui", "query", "ext:pdf", "size:>1mb"],
        &["ui", "select", "task", "7"],
        &["ui", "moment", "1700000000"],
    ];
    for args in commands {
        let out = ve(args, &path, home.path());
        assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
        assert_eq!(text(&out.stdout), "", "{args:?}");
    }
    let out = ve(&["ui", "status"], &path, home.path());
    assert!(out.status.success(), "{}", text(&out.stderr));
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        status,
        json!({
            "page": "work",
            "query": "ext:pdf size:>1mb",
            "selection": { "kind": "Task", "id": "7", "name": "Sync Data" },
            "selected_entries": 0,
            "moment": 1_700_000_000,
            "span": null,
            "dialogs": [],
            "errors": [],
        })
    );

    // The window's refusal comes back as it gave it; what `ve` cannot read never reaches it.
    let missing = ve(&["ui", "select", "task", "8"], &path, home.path());
    assert_eq!(missing.status.code(), Some(2));
    let err = text(&missing.stderr);
    assert!(err.contains("nothing to select for Task(8)"), "{err}");
    let bad = ve(&["ui", "open", "trash"], &path, home.path());
    assert_eq!(bad.status.code(), Some(2));
    let err = text(&bad.stderr);
    assert!(err.contains("no page `trash`"), "{err}");
    let clean = ve(&["ui", "clean"], &path, home.path());
    assert_eq!(clean.status.code(), Some(2));
    let err = text(&clean.stderr);
    assert!(err.contains("unknown ui command `clean`"), "{err}");

    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            ui::Command::Open(Page::Browse),
            ui::Command::Query("ext:pdf size:>1mb".into()),
            ui::Command::Select(Target::Task(7)),
            ui::Command::Moment(Moment::At(1_700_000_000)),
            ui::Command::Status,
            ui::Command::Select(Target::Task(8)),
        ]
    );
}

#[test]
fn says_so_when_no_window_is_open_or_no_app_runs() {
    let home = tempfile::tempdir().unwrap();
    let tray = socket_path(home.path(), "tray");
    host(&tray, ui::no_window());
    let out = ve(&["ui", "open", "browse"], &tray, home.path());
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(ui::NO_WINDOW), "{}", text(&out.stderr));

    let nothing = socket_path(home.path(), "nothing");
    let out = ve(&["ui", "status"], &nothing, home.path());
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("the app is not running"), "{}", text(&out.stderr));
}

#[test]
fn commands_lists_every_command_with_its_arguments() {
    let home = tempfile::tempdir().unwrap();
    let out = ve(&["ui", "commands"], &socket_path(home.path(), "none"), home.path());
    assert!(out.status.success(), "{}", text(&out.stderr));
    let listed = text(&out.stdout);
    for spec in ui::COMMANDS {
        assert!(listed.contains(format!("{} {}", spec.name, spec.args).trim_end()), "{listed}");
    }
    for page in Page::ALL {
        assert!(listed.contains(page.name()), "{listed}");
    }
}
