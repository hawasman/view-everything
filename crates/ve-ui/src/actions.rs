//! What the window does to Entries, for every list that shows them (Browse's tree and flat list,
//! Duplicates, the Inspector): the context menu (Open, Show in file manager, Copy path, Show in
//! Browse, Zoom in, Sync this folder, Export to CSV, Move to Trash, ...), the Trash
//! confirmation dialog, Sync this folder and Show in Browse. The README's "Entry actions" has the
//! API.
//!
//! Whatever needs the Index runs off the UI thread ([`later`]) and hands its answer back at the
//! start of a frame ([`poll`]); a frame never waits for a Sync. What an action has to say (copied,
//! moved to the Trash, could not open) is the [`Actions::note`], which the page that asked draws
//! with [`note`].

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use rune::{Cx, El, PointerPress, Tx, Waker, row, text};
use ve_core::{EntryId, Index};
use ve_engine::ui::{Command, Page};

use crate::commands;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};

mod export;
mod menu;
mod trash;

pub use menu::Menu;
pub use trash::TrashAsk;

/// Open and Show in file manager take at most this many Entries at once.
pub const MAX_OPEN: usize = 10;

/// The actions' part of the window's state: the open context menu or Trash dialog, and the last
/// thing an action said.
#[derive(Default)]
pub struct Actions {
    menu: Option<Menu>,
    trash: Option<TrashAsk>,
    /// A Trash is running (this window's), so a second is not started.
    trashing: bool,
    /// What the last action said, for the page that asked to show.
    pub note: Option<String>,
}

impl Actions {
    /// The dialogs and menus open now, by title, as `ve ui status` reports them.
    pub fn open_dialogs(&self) -> Vec<String> {
        let menu = self.menu.as_ref().map(|_| "Entry menu".to_owned());
        let trash = self.trash.as_ref().map(|t| t.title().to_owned());
        menu.into_iter().chain(trash).collect()
    }

    /// Whether a menu or dialog of the actions is open: Esc is theirs then.
    pub fn is_open(&self) -> bool {
        self.menu.is_some() || self.trash.is_some()
    }
}

/// Work handed back to the UI thread.
type Job = Box<dyn FnOnce(&mut State) + Send>;

static INBOX: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static WAKER: OnceLock<Waker> = OnceLock::new();

/// `AppSpec::setup` (through `hooks`): keeps the waker [`later`] uses.
pub fn setup(waker: Waker) {
    let _ = WAKER.set(waker);
}

/// Asks the window for a frame, once `setup` has handed over the waker: for work off the UI thread
/// that changed what a page shows.
pub fn wake() {
    if let Some(wake) = WAKER.get() {
        wake();
    }
}

/// `AppSpec::poll` (through `hooks`): applies what finished off the UI thread since the last frame.
/// Returns whether anything did.
pub fn poll(s: &mut State) -> bool {
    let jobs = std::mem::take(&mut *INBOX.lock().unwrap_or_else(|e| e.into_inner()));
    let changed = !jobs.is_empty();
    for job in jobs {
        job(s);
    }
    changed
}

/// Runs `work` on a thread of its own (it may take the Index's read lock), then `apply` with its
/// answer on the UI thread at the start of the next frame.
pub fn later<R: Send + 'static>(name: &str, work: impl FnOnce() -> R + Send + 'static, apply: impl FnOnce(&mut State, R) + Send + 'static) {
    let run = move || {
        let answer = work();
        INBOX
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Box::new(move |s: &mut State| apply(s, answer)));
        wake();
    };
    if let Err(e) = std::thread::Builder::new().name(format!("ve-ui {name}")).spawn(run) {
        eprintln!("Could not start {name}: {e}");
    }
}

/// Says `words` where the page that asked shows notes.
pub fn say(s: &mut State, words: impl Into<String>) {
    s.actions.note = Some(words.into());
}

/// Opens the context menu of `ids` (the list's selection, `last` the row right-clicked) at `at`.
/// What it offers is read off the UI thread first; the menu opens once it is.
pub fn open_menu(s: &mut State, ids: Vec<EntryId>, last: EntryId, at: PointerPress) {
    let Some(engine) = s.engine.clone() else { return };
    s.actions.menu = None;
    let mounted = s.reading.settings.mounted.clone().unwrap_or_default();
    let keys = s.page == Page::Browse;
    later(
        "entry menu",
        move || menu::Facts::read(&engine, ids, last, &mounted),
        move |s, facts| {
            if let Some(facts) = facts {
                s.actions.menu = Some(Menu { at, facts, keys });
            }
        },
    );
}

/// Asks before moving `ids` to the Trash (a folder takes what is under it); says why instead when
/// they can't go.
pub fn ask_trash(s: &mut State, ids: Vec<EntryId>) {
    let Some(engine) = s.engine.clone() else { return };
    if s.actions.trashing || ids.is_empty() {
        return;
    }
    let mounted = s.reading.settings.mounted.clone().unwrap_or_default();
    later(
        "trash check",
        move || TrashAsk::read(&engine, &ids, &mounted),
        |s, ask| match ask {
            Ok(Some(ask)) => s.actions.trash = Some(ask),
            Ok(None) => {}
            Err(why) => say(s, why),
        },
    );
}

/// Syncs the folder `id` is (a file's parent, for a file) alone, as a Task.
pub fn sync_folder(s: &mut State, id: EntryId) {
    let Some(engine) = s.engine.clone() else { return };
    later(
        "sync folder",
        move || {
            let index = engine.shared.index.read();
            if !index.is_live(id) {
                return Err("That Entry is no longer in the Index.".to_owned());
            }
            let folder = ve_engine::folder_of(&index, id);
            if !ve_engine::can_sync_folder(&index, folder) {
                return Err(ve_engine::WHOLE_ONLY.to_owned());
            }
            let path = index.path(folder);
            drop(index);
            if engine.shared.folder_syncing(folder) {
                return Ok(format!("{} is already syncing.", path.display()));
            }
            engine.sync_folder(folder);
            Ok(format!("Syncing {}.", path.display()))
        },
        |s, said| say(s, said.unwrap_or_else(|e| e)),
    );
}

/// Show in Browse: opens Browse with the Query zoomed to the folder holding the Entry at `path` (a
/// Location's root zooms to itself) and, once that View is in, selects the Entry. The rest of the
/// Query stays unless it hides the Entry; then the Query is the folder alone.
pub fn show_in_browse(s: &mut State, path: PathBuf) {
    let Some(engine) = s.engine.clone() else { return };
    let query = s.query.text.clone();
    later(
        "show in browse",
        move || {
            let index = engine.shared.index.read();
            let id = index.find_path(&path)?;
            let folder = index.parent(id).unwrap_or(id);
            let term = ve_ui_model::scope::term(&index, folder);
            let shown = engine.shared.view.lock().as_ref().is_some_and(|v| v.filter.is_shown(id));
            let text = if shown {
                ve_ui_model::scope::set(&query, term.as_deref())
            } else {
                term.unwrap_or_default()
            };
            Some((id, text))
        },
        |s, found| match found {
            Some((id, text)) => {
                // Not `commands::open`: the Inspector keeps the Entry it was asked from.
                s.page = Page::Browse;
                let _ = commands::run(s, Command::Query(text.clone()));
                crate::pages::browse::reveal(s, id, text);
            }
            None => say(s, "That Entry is no longer in the Index."),
        },
    );
}

/// Puts `folder`'s scope in the Query in place of any other (or takes it out, for `None`), so
/// every list follows and the rest of the Query still applies.
pub fn zoom(s: &mut State, folder: Option<EntryId>) {
    let Some(engine) = s.engine.clone() else { return };
    later(
        "zoom",
        move || {
            let index = engine.shared.index.read();
            folder
                .filter(|&id| index.is_live(id))
                .map(|id| ve_ui_model::scope::term(&index, id))
        },
        move |s, term| {
            // A folder that left the Index zooms nowhere.
            if folder.is_some() && term.is_none() {
                return;
            }
            let text = ve_ui_model::scope::set(&s.query.text, term.flatten().as_deref());
            let _ = commands::run(s, Command::Query(text));
        },
    );
}

/// Writes `ids` (or, for `None`, everything the Query matches: the flat list) to a CSV file in
/// the Downloads folder, largest first.
pub fn export_csv(s: &mut State, ids: Option<Vec<EntryId>>) {
    let Some(engine) = s.engine.clone() else { return };
    later("export", move || export::write(&engine, ids), say);
}

/// The open menu or dialog, drawn at the root of the page that opened it (inside a scroll area it
/// would be clipped). Nothing when none is open.
pub fn view(s: &State, cx: &mut Cx<State>, p: &Palette) -> Vec<El> {
    let window = cx.window_size();
    let menu = s.actions.menu.as_ref().map(|m| m.view(window, p));
    let trash = s.actions.trash.as_ref().map(|t| t.view(window, p));
    menu.into_iter().chain(trash).collect()
}

/// The last thing an action said, with a button that dismisses it.
pub fn note(s: &State, p: &Palette) -> Option<El> {
    let words = s.actions.note.as_deref()?;
    Some(
        row()
            .key("actions/note")
            .w_full()
            .gap(theme::GAP)
            .center_y()
            .child(
                text(words)
                    .key("actions/note/text")
                    .font(theme::SMALL)
                    .color(p.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .child(widgets::button(
                "actions/note/dismiss",
                "Dismiss",
                Kind::Ghost,
                false,
                p,
                |s: &mut State, _: &mut Tx| s.actions.note = None,
            )),
    )
}

/// Moves `paths` to the Trash off the UI thread, then says what happened.
fn start_trash(s: &mut State, paths: Vec<PathBuf>) {
    let Some(engine) = s.engine.clone() else { return };
    s.actions.trashing = true;
    later(
        "trash",
        move || engine.move_to_trash(paths),
        |s, trashed| {
            s.actions.trashing = false;
            // The Inspector no longer shows an Entry that went to the Trash.
            let gone = s
                .selection
                .as_ref()
                .is_some_and(|sel| sel.kind == "Entry" && trashed.moved.iter().any(|m| std::path::Path::new(&sel.id).starts_with(m)));
            if gone {
                s.selection = None;
            }
            say(s, trash::message(&trashed.moved, trashed.missing.len(), trashed.error()));
        },
    );
}

/// `ids` without any Entry whose ancestor is also in `ids`: a folder takes its descendants
/// with it.
fn top_level(index: &Index, ids: &[EntryId]) -> Vec<EntryId> {
    let chosen: std::collections::HashSet<EntryId> = ids.iter().copied().collect();
    ids.iter()
        .copied()
        .filter(|&id| !std::iter::successors(index.parent(id), |&p| index.parent(p)).any(|a| chosen.contains(&a)))
        .collect()
}

#[cfg(test)]
mod tests;
