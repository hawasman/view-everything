//! The window's commands (`ve_engine::ui`): the rail, the window's keys and `ve ui` over the
//! engine socket all change the window through [`run`], and `ve ui status` reads it through
//! [`status`]. None changes data.

use std::path::Path;

use ve_engine::Engine;
use ve_engine::timeline::Moment;
use ve_engine::ui::{Command, Page, Selection, Status, Target};

use crate::pages;
use crate::state::State;

/// Runs `command` on the window.
pub fn run(s: &mut State, command: Command) -> Result<(), String> {
    match command {
        Command::Open(page) => open(s, page),
        Command::Query(text) => {
            s.query.replace_text(text);
            query_changed(s);
        }
        Command::Select(target) => select(s, target)?,
        Command::Moment(moment) => {
            // Back to Live ends the Span too.
            if moment == Moment::Live {
                s.span = None;
            }
            s.moment = moment;
        }
        Command::Span(span) => s.span = span,
        Command::Status => {}
    }
    Ok(())
}

/// Shows `page`. Leaving a page clears the Inspector (ADR-0015).
pub fn open(s: &mut State, page: Page) {
    if s.page != page {
        s.selection = None;
    }
    s.page = page;
}

/// The Query box's text changed: the Engine runs it, and typing on a page that has no Query
/// opens Browse (ADR-0015).
pub fn query_changed(s: &mut State) {
    if s.query.text == s.sent_query {
        return;
    }
    s.sent_query.clone_from(&s.query.text);
    if !s.query.text.is_empty() && !pages::def(s.page).has_query {
        open(s, Page::Browse);
    }
    if let Some(engine) = &s.engine {
        engine.set_query(s.query.text.clone());
    }
}

/// Esc: drops the Query's terms but its scope, then the scope too; with no Query, clears the
/// Inspector. Says whether it did anything.
pub fn escape(s: &mut State) -> bool {
    if !s.query.text.is_empty() {
        let kept = ve_ui_model::scope::keep_scope(&s.query.text);
        let next = if kept == s.query.text { String::new() } else { kept };
        let _ = run(s, Command::Query(next));
        return true;
    }
    s.selection.take().is_some()
}

/// Puts `target` in the Inspector, on the page that lists it. Takes the Index's read lock on
/// this thread; the engine socket resolves the target off the UI thread first ([`resolve`]).
fn select(s: &mut State, target: Target) -> Result<(), String> {
    let Some(engine) = s.engine.clone() else {
        return Err("no Index is loaded in this window".to_owned());
    };
    let (page, selection) = resolve(&engine, target, s.moment)?;
    show(s, page, selection);
    Ok(())
}

/// Shows `selection` in the Inspector on `page`.
pub fn show(s: &mut State, page: Page, selection: Selection) {
    open(s, page);
    s.selection = Some(selection);
}

/// What `target` is and the page that lists it, read from the Engine at `moment`. Takes the
/// Index's read lock, which a Sync can hold: call it off the UI thread.
pub fn resolve(engine: &Engine, target: Target, moment: Moment) -> Result<(Page, Selection), String> {
    Ok(match target {
        Target::Entry(path) => {
            let index = engine.shared.index.read();
            let id = index
                .find_path(&path)
                .ok_or_else(|| format!("no Entry at {} in the Index", path.display()))?;
            let selection = Selection {
                kind: "Entry",
                id: index.path(id).display().to_string(),
                name: index.display_name(id).into_owned(),
            };
            (Page::Browse, selection)
        }
        Target::Location(name) => {
            let index = engine.shared.index.read();
            let mount = Path::new(&name);
            let volume = index
                .volumes()
                .map(|(_, v)| v)
                .find(|v| v.identity == name || v.mount.as_path() == mount || v.name.as_deref() == Some(name.as_str()))
                .ok_or_else(|| format!("no Location named {name}"))?;
            let selection = Selection {
                kind: "Location",
                id: volume.identity.clone(),
                name: volume.name.clone().unwrap_or_else(|| volume.mount.display().to_string()),
            };
            (Page::Work, selection)
        }
        Target::Task(id) => {
            let task = engine.shared.tasks.find(id).ok_or_else(|| format!("no Task {id}"))?;
            let selection = Selection {
                kind: "Task",
                id: id.to_string(),
                name: task.label,
            };
            (Page::Work, selection)
        }
        Target::Process(pid) => {
            let table = engine.perf.processes(moment);
            let process = table
                .as_ref()
                .and_then(|t| t.by_pid(pid))
                .ok_or_else(|| format!("no process {pid} at the Moment"))?;
            let selection = Selection {
                kind: "Process",
                id: pid.to_string(),
                name: process.name.to_string(),
            };
            (Page::Performance, selection)
        }
        Target::Program(path) => (Page::Network, pages::network::select_program(&path)),
    })
}

/// The window as `ve ui status` reports it.
pub fn status(s: &State) -> Status {
    let errors = s.problems().cloned().collect();
    Status {
        page: s.page,
        query: s.query.text.clone(),
        selection: s.selection.clone(),
        // The list Browse shows.
        selected_entries: match s.page {
            Page::Browse => s.browse.shown().map_or(0, |t| t.selection().count()),
            _ => 0,
        },
        moment: s.moment,
        span: s.span,
        dialogs: open_dialogs(s),
        errors,
    }
}

/// The dialogs and menus open in the window, as `ve ui status` names them.
pub fn open_dialogs(s: &State) -> Vec<String> {
    s.actions
        .open_dialogs()
        .into_iter()
        .chain(s.browse.saved.as_ref().map(|_| "Saved Queries".to_owned()))
        .chain(s.cleaner.open_dialog().map(str::to_owned))
        .chain(s.work.open_dialog().map(str::to_owned))
        .chain(s.network.open_dialog().map(str::to_owned))
        .collect()
}

/// Whether the window shows Live: the Moment is, and no Span is set where one is read (Network;
/// other pages ignore it).
pub fn is_live(s: &State) -> bool {
    s.moment == Moment::Live && (s.span.is_none() || s.page != Page::Network)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_moves_the_page_and_clears_the_inspector() {
        let mut s = State {
            selection: Some(Selection {
                kind: "Task",
                id: "1".into(),
                name: "Sync".into(),
            }),
            ..State::default()
        };
        run(&mut s, Command::Open(Page::Work)).unwrap();
        assert_eq!(status(&s).page, Page::Work);
        assert_eq!(s.selection, None);
    }

    #[test]
    fn typing_a_query_off_browse_opens_browse() {
        let mut s = State::default();
        run(&mut s, Command::Query("ext:pdf".into())).unwrap();
        let st = status(&s);
        assert_eq!((st.page, st.query.as_str()), (Page::Browse, "ext:pdf"));
        // Clearing it stays where it is.
        run(&mut s, Command::Open(Page::Cleaner)).unwrap();
        run(&mut s, Command::Query(String::new())).unwrap();
        assert_eq!(status(&s).page, Page::Cleaner);
    }

    #[test]
    fn escape_clears_the_query_then_the_inspector() {
        let mut s = State::default();
        run(&mut s, Command::Query("big".into())).unwrap();
        s.selection = Some(Selection {
            kind: "Entry",
            id: "/a".into(),
            name: "a".into(),
        });
        assert!(escape(&mut s));
        assert_eq!(s.query.text, "");
        assert!(s.selection.is_some());
        assert!(escape(&mut s));
        assert_eq!(s.selection, None);
        assert!(!escape(&mut s));
    }

    #[test]
    fn select_without_an_index_says_why() {
        let mut s = State::default();
        let err = run(&mut s, Command::Select(Target::Task(1))).unwrap_err();
        assert!(err.contains("no Index"), "{err}");
    }

    #[test]
    fn moment_moves_and_status_reports_it() {
        let mut s = State::default();
        run(&mut s, Command::Moment(Moment::At(5))).unwrap();
        assert!(!is_live(&s));
        assert_eq!(status(&s).moment, Moment::At(5));
    }

    #[test]
    fn the_span_is_set_reported_and_back_to_live_clears_it() {
        use ve_engine::ui::Span;
        let mut s = State {
            page: Page::Network,
            ..State::default()
        };
        let span = Span { from: 100, to: 400 };
        run(&mut s, Command::Span(Some(span))).unwrap();
        assert!(!is_live(&s), "a Span is not Live");
        assert_eq!(status(&s).span, Some(span));
        assert_eq!(status(&s).to_json()["span"]["to"].as_i64(), Some(400));
        run(&mut s, Command::Moment(Moment::At(200))).unwrap();
        assert_eq!(s.span, Some(span), "moving the Moment keeps it");
        run(&mut s, Command::Moment(Moment::Live)).unwrap();
        assert_eq!((s.span, s.moment), (None, Moment::Live));
        run(&mut s, Command::Span(Some(span))).unwrap();
        run(&mut s, Command::Span(None)).unwrap();
        assert!(is_live(&s));
    }
}
