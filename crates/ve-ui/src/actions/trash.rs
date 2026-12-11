//! Move to Trash: the confirmation dialog, built from `crate::controls`, and what is read before it
//! opens (what goes, how much, and whether it can).

use std::path::PathBuf;

use rune::{El, Tx, col, row, text};
use ve_core::{EntryId, Index};
use ve_engine::Engine;
use ve_engine::format::{counted, size};
use ve_scan::VolumeInfo;

use crate::controls;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};

/// Paths the dialog lists before "…and N more".
const LISTED: usize = 8;

/// The open Trash dialog: what goes, and its On-disk Size with everything under it.
pub struct TrashAsk {
    paths: Vec<PathBuf>,
    total: u64,
}

impl TrashAsk {
    /// What moving `ids` to the Trash would move: `Ok(None)` when none is left in the Index,
    /// `Err` with the reason when they can't go. Takes the Index's read lock: call it off the UI
    /// thread.
    pub fn read(engine: &Engine, ids: &[EntryId], mounted: &[VolumeInfo]) -> Result<Option<TrashAsk>, String> {
        let index = engine.shared.index.read();
        let live: Vec<EntryId> = ids.iter().copied().filter(|&id| index.is_live(id)).collect();
        let ids = super::top_level(&index, &live);
        if let Some(why) = ids.iter().find_map(|&id| blocker(&index, mounted, id)) {
            return Err(why);
        }
        if ids.is_empty() {
            return Ok(None);
        }
        Ok(Some(TrashAsk {
            total: ids.iter().map(|&id| subtree_on_disk(&index, id)).sum(),
            paths: ids.iter().map(|&id| index.path(id)).collect(),
        }))
    }

    /// A dialog over fixed paths, for tests.
    #[cfg(test)]
    pub fn scene(paths: Vec<PathBuf>, total: u64) -> TrashAsk {
        TrashAsk { paths, total }
    }

    pub fn title(&self) -> &'static str {
        if self.paths.len() == 1 {
            "Move to Trash?"
        } else {
            "Move these items to Trash?"
        }
    }

    /// The words under the title.
    fn description(&self) -> String {
        let one = self.paths.len() == 1;
        format!(
            "{}, {} on disk. {} can be restored from the Trash, and keep{} using space until the Trash is emptied.",
            counted(self.paths.len() as u64, "item"),
            size(self.total),
            if one { "It" } else { "They" },
            if one { "s" } else { "" }
        )
    }

    pub fn view(&self, window: (f32, f32), p: &Palette) -> El {
        let mut list = col().key("actions/trash/list").w_full().gap(theme::TIGHT);
        for path in self.paths.iter().take(LISTED) {
            list = list.child(text(path.display().to_string()).font(theme::SMALL).color(p.text).truncate());
        }
        if self.paths.len() > LISTED {
            list = list.child(
                text(format!("…and {} more", self.paths.len() - LISTED))
                    .font(theme::SMALL)
                    .color(p.muted),
            );
        }
        let body = col()
            .w_full()
            .gap(theme::GAP)
            .child(text(self.description()).font(theme::BODY).color(p.text).wrap())
            .child(list);
        let footer = row()
            .w_full()
            .gap(theme::INNER)
            .justify_end()
            .child(widgets::button(
                "actions/trash/cancel",
                "Cancel",
                Kind::Secondary,
                false,
                p,
                |s: &mut State, _: &mut Tx| s.actions.trash = None,
            ))
            .child(widgets::button(
                "actions/trash/ok",
                "Move to Trash",
                Kind::Primary,
                false,
                p,
                |s: &mut State, _: &mut Tx| {
                    if let Some(ask) = s.actions.trash.take() {
                        super::start_trash(s, ask.paths);
                    }
                },
            ));
        controls::dialog("actions/trash", self.title(), body, footer, window, p, |s: &mut State| {
            s.actions.trash = None
        })
    }
}

/// Why `id` can't go to the Trash, if it can't: a Remote, an Offline Volume, a read-only mount, or
/// a whole Volume.
pub fn blocker(index: &Index, mounted: &[VolumeInfo], id: EntryId) -> Option<String> {
    let volume = index.volume(index.volume_of(id)?)?;
    if let Some(reason) = ve_engine::volume_blocker(volume, mounted) {
        return Some(reason);
    }
    index
        .parent(id)
        .is_none()
        .then(|| "A whole Volume can't be moved to the Trash.".into())
}

/// On-disk Size of an Entry and everything beneath it, whatever the Query.
fn subtree_on_disk(index: &Index, id: EntryId) -> u64 {
    let mut total = 0;
    let mut stack = vec![id];
    while let Some(current) = stack.pop() {
        total += index.on_disk(current);
        stack.extend(index.children(current));
    }
    total
}

/// What a finished Trash says.
pub fn message(moved: &[PathBuf], missing: usize, error: Option<String>) -> String {
    let mut words = match moved.len() {
        0 => String::new(),
        1 => format!("Moved {} to the Trash.", moved[0].display()),
        n => format!("Moved {n} items to the Trash."),
    };
    match missing {
        0 => {}
        1 => words.push_str(" 1 item was already gone and left the Index."),
        n => words.push_str(&format!(" {} were already gone and left the Index.", counted(n as u64, "item"))),
    }
    if let Some(error) = error {
        words.push_str(&format!(" Not moved: {error}"));
    }
    words.trim().to_owned()
}
