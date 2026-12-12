//! The Entry context menu: what it offers is read off the UI thread ([`Facts::read`]); the menu
//! itself only draws that and runs the chosen action.

use std::path::PathBuf;

use rune::{Align, Color, El, PointerPress, Side, Tx, col, el, row, text};
use ve_core::EntryId;
use ve_engine::Engine;
use ve_scan::VolumeInfo;

use super::MAX_OPEN;
use crate::state::State;
use crate::theme::{self, Palette};

/// A menu row's height and the menu's width.
const ITEM_H: f32 = theme::CONTROL_H_SMALL;
const MENU_W: f32 = 260.0;

/// Everything the menu needs from the Index, read once when it opens.
pub struct Facts {
    /// The Entries it acts on, live ones only, and the one right-clicked.
    ids: Vec<EntryId>,
    last: EntryId,
    paths: Vec<PathBuf>,
    /// The path of `last`, for Show in Browse.
    last_path: PathBuf,
    /// What Copy path and Copy name and size put on the clipboard.
    paths_text: String,
    names_sizes: String,
    /// Where Open terminal here opens.
    terminal: Option<PathBuf>,
    /// The folder Zoom in and Sync this folder take: `last`, or a file's parent.
    folder: EntryId,
    can_sync: bool,
    syncing: bool,
    /// Zoom out: `Some(parent)` while the Query is zoomed into a folder (`Some(None)` out to the
    /// whole Index).
    zoom_out: Option<Option<EntryId>>,
    /// Why these can't go to the Trash, if so.
    blocker: Option<String>,
}

impl Facts {
    /// Reads what the menu of `ids` offers; `None` when `last` left the Index. Takes the Index's
    /// read lock: call it off the UI thread.
    pub fn read(engine: &Engine, ids: Vec<EntryId>, last: EntryId, mounted: &[VolumeInfo]) -> Option<Facts> {
        let index = engine.shared.index.read();
        if !index.is_live(last) {
            return None;
        }
        let view = engine.shared.view.lock().clone();
        let mut ids: Vec<EntryId> = ids.into_iter().filter(|&id| index.is_live(id)).collect();
        if !ids.contains(&last) {
            ids.push(last);
        }
        let folder = ve_engine::folder_of(&index, last);
        let names_sizes = match &view {
            Some(v) => ve_ui_model::entry_actions::names_and_sizes_text(&index, &v.filter, &ids),
            None => String::new(),
        };
        let zoom_out = view
            .as_ref()
            .and_then(|v| ve_ui_model::treemap::zoom_root(&index, v).folder())
            .map(|root| index.parent(root));
        let blocker = ids.iter().find_map(|&id| super::trash::blocker(&index, mounted, id));
        Some(Facts {
            paths: ids.iter().map(|&id| index.path(id)).collect(),
            last_path: index.path(last),
            paths_text: ve_ui_model::entry_actions::paths_text(&index, &ids),
            names_sizes,
            terminal: ve_ui_model::entry_actions::terminal_folder(&index, last),
            folder,
            can_sync: ve_engine::can_sync_folder(&index, folder),
            syncing: engine.shared.folder_syncing(folder),
            zoom_out,
            blocker,
            ids,
            last,
        })
    }
}

/// An open context menu: where, and what it offers.
pub struct Menu {
    pub at: PointerPress,
    pub facts: Facts,
    /// Opened on Browse's lists, whose keys run some of its rows: the rows name them (#151).
    pub keys: bool,
}

/// What a menu row does.
#[derive(Clone, Copy)]
enum Act {
    Open,
    Reveal,
    Terminal,
    CopyPath,
    CopyNameSize,
    ShowInBrowse,
    ZoomIn,
    ZoomOut,
    Sync,
    Export,
    Trash,
}

/// A menu row, a line of explanation under the one before, or a rule.
enum Line {
    Item(&'static str, Act, bool),
    Why(String),
    Rule,
}

impl Menu {
    /// The key that does what `act` does on the list the menu came from, if one does: Enter
    /// opens a file and zooms into a folder (the last clicked), Delete asks to Trash.
    fn shortcut(&self, act: Act) -> Option<&'static str> {
        let is_folder = self.facts.folder == self.facts.last;
        match act {
            _ if !self.keys => None,
            Act::Open if !is_folder && self.facts.ids.len() == 1 => Some("Enter"),
            Act::ZoomIn if is_folder => Some("Enter"),
            Act::Trash => Some("Delete"),
            _ => None,
        }
    }

    fn lines(&self) -> Vec<Line> {
        let f = &self.facts;
        let many = f.ids.len() > 1;
        let too_many = f.ids.len() > MAX_OPEN;
        let mut lines = vec![
            Line::Item("Open", Act::Open, too_many),
            Line::Item("Show in file manager", Act::Reveal, too_many),
            Line::Item(
                if many {
                    "Open terminal at last clicked"
                } else {
                    "Open terminal here"
                },
                Act::Terminal,
                f.terminal.is_none(),
            ),
            Line::Item(if many { "Copy paths" } else { "Copy path" }, Act::CopyPath, false),
            Line::Item("Copy name and size", Act::CopyNameSize, false),
        ];
        if too_many {
            lines.push(Line::Why(format!("Open and Show in file manager take up to {MAX_OPEN} Entries")));
        }
        lines.extend([
            Line::Rule,
            Line::Item("Show in Browse", Act::ShowInBrowse, false),
            Line::Item(if many { "Zoom in last clicked" } else { "Zoom in" }, Act::ZoomIn, false),
            Line::Item("Zoom out", Act::ZoomOut, f.zoom_out.is_none()),
            Line::Rule,
            Line::Item(
                if many { "Sync last clicked folder" } else { "Sync this folder" },
                Act::Sync,
                !f.can_sync || f.syncing,
            ),
        ]);
        if !f.can_sync {
            lines.push(Line::Why(ve_engine::WHOLE_ONLY.to_owned()));
        }
        lines.extend([
            Line::Item(if many { "Export selection to CSV" } else { "Export to CSV" }, Act::Export, false),
            Line::Rule,
            Line::Item("Move to Trash…", Act::Trash, f.blocker.is_some()),
        ]);
        if let Some(why) = &f.blocker {
            lines.push(Line::Why(why.clone()));
        }
        lines
    }

    pub fn view(&self, window: (f32, f32), p: &Palette) -> El {
        let mut menu = col()
            .key("actions/menu")
            .role("menu")
            .label("Entry menu")
            .modal(true, |s: &mut State| s.actions.menu = None)
            // Below and right of the press; it flips above when there is no room below, and
            // stays inside the window. Anchored, it draws above the dock and status strip.
            .anchored_fit("actions/menu/at", Side::Bottom, Align::Start, 0.0)
            .w(MENU_W)
            .padding(theme::TIGHT)
            .radius(theme::RADIUS_CONTROL)
            .fill(p.surface)
            .border(1.0, p.border);
        for (i, line) in self.lines().into_iter().enumerate() {
            menu = menu.child(match line {
                Line::Item(label, act, disabled) => item(i, label, act, disabled, self.shortcut(act), p),
                Line::Why(words) => row()
                    .h(ITEM_H)
                    .px(theme::INNER)
                    .center_y()
                    .child(text(words).font(theme::SMALL).color(p.muted).truncate()),
                Line::Rule => el().w_full().h(1.0).my(theme::TIGHT).fill(p.rule),
            });
        }
        // A point over the whole window where the press was, for the menu to hang from.
        el().key("actions/menu/layer")
            .anchored_backdrop("shell")
            .size(window.0, window.1)
            .child(el().key("actions/menu/at").absolute(self.at.x, self.at.y).size(1.0, 1.0))
            .child(menu)
    }
}

fn item(i: usize, label: &'static str, act: Act, disabled: bool, shortcut: Option<&'static str>, p: &Palette) -> El {
    let mut r = row()
        .key(format!("actions/menu/{i}"))
        .role("menuitem")
        .label(label)
        .h(ITEM_H)
        .px(theme::INNER)
        .center_y()
        .radius(theme::RADIUS_CHIP)
        .fill(Color::TRANSPARENT)
        .child(
            text(label)
                .font(theme::BODY)
                .color(if disabled { p.muted } else { p.text })
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some(key) = shortcut {
        r = r.child(text(key).font(theme::SMALL).color(p.muted).a11y_hidden());
    }
    if disabled {
        r.disabled(true)
    } else {
        r.focusable(true)
            .hover(p.active)
            .on_press(move |s: &mut State, tx: &mut Tx| run(s, act, tx))
    }
}

/// Runs `act` on the open menu's Entries and closes it.
fn run(s: &mut State, act: Act, tx: &mut Tx) {
    let Some(Menu { facts: f, .. }) = s.actions.menu.take() else {
        return;
    };
    match act {
        Act::Open | Act::Reveal => {
            for path in &f.paths {
                let done = match act {
                    Act::Open => tx.open_path(path),
                    _ => tx.reveal_path(path),
                };
                if let Err(e) = done {
                    super::say(s, format!("Could not open {}: {e}", path.display()));
                }
            }
        }
        Act::Terminal => {
            if let Some(dir) = f.terminal
                && let Err(e) = ve_ui_model::entry_actions::open_terminal(&dir)
            {
                super::say(s, format!("Could not open a terminal: {e}"));
            }
        }
        Act::CopyPath => {
            tx.copy(f.paths_text);
            super::say(
                s,
                if f.paths.len() > 1 {
                    format!("Copied {} paths", f.paths.len())
                } else {
                    "Copied path".to_owned()
                },
            );
        }
        Act::CopyNameSize => {
            tx.copy(f.names_sizes);
            super::say(s, "Copied name and size");
        }
        Act::ShowInBrowse => super::show_in_browse(s, f.last_path),
        Act::ZoomIn => super::zoom(s, Some(f.folder)),
        Act::ZoomOut => {
            if let Some(parent) = f.zoom_out {
                super::zoom(s, parent);
            }
        }
        Act::Sync => super::sync_folder(s, f.last),
        Act::Export => super::export_csv(s, Some(f.ids)),
        Act::Trash => super::ask_trash(s, f.ids),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(entries: usize, can_sync: bool, blocker: Option<&str>) -> Menu {
        let ids: Vec<EntryId> = (0..entries as u32).map(EntryId).collect();
        Menu {
            at: PointerPress { x: 0.0, y: 0.0 },
            facts: Facts {
                last: ids[0],
                paths: ids.iter().map(|id| PathBuf::from(format!("/e{}", id.0))).collect(),
                last_path: "/e0".into(),
                paths_text: String::new(),
                names_sizes: String::new(),
                terminal: Some("/".into()),
                folder: ids[0],
                can_sync,
                syncing: false,
                zoom_out: None,
                blocker: blocker.map(str::to_owned),
                ids,
            },
            keys: true,
        }
    }

    /// Each row's label and whether it is enabled.
    fn items(m: &Menu) -> Vec<(&'static str, bool)> {
        m.lines()
            .into_iter()
            .filter_map(|l| match l {
                Line::Item(label, _, disabled) => Some((label, !disabled)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn browse_menu_names_the_keys_that_run_its_rows() {
        let mut m = menu(1, true, None);
        // `folder == last`: a folder, which Enter zooms into.
        assert_eq!(m.shortcut(Act::ZoomIn), Some("Enter"));
        assert_eq!(m.shortcut(Act::Open), None);
        assert_eq!(m.shortcut(Act::Trash), Some("Delete"));
        m.facts.folder = EntryId(99);
        assert_eq!(m.shortcut(Act::Open), Some("Enter"));
        assert_eq!(m.shortcut(Act::ZoomIn), None);
        m.keys = false;
        assert_eq!(m.shortcut(Act::Trash), None);
    }

    #[test]
    fn one_entry_offers_every_action_and_zoom_out_waits_for_a_zoom() {
        let m = menu(1, true, None);
        let items = items(&m);
        for label in [
            "Open",
            "Copy path",
            "Show in Browse",
            "Zoom in",
            "Sync this folder",
            "Export to CSV",
            "Move to Trash…",
        ] {
            assert!(items.contains(&(label, true)), "{label}: {items:?}");
        }
        assert!(items.contains(&("Zoom out", false)));
    }

    #[test]
    fn many_entries_say_so_and_too_many_cannot_be_opened() {
        let items = items(&menu(MAX_OPEN + 1, true, None));
        assert!(items.contains(&("Copy paths", true)));
        assert!(items.contains(&("Open", false)));
        assert!(items.contains(&("Show in file manager", false)));
        assert!(items.contains(&("Export selection to CSV", true)));
    }

    #[test]
    fn a_blocker_or_a_whole_only_remote_disables_trash_and_sync_and_says_why() {
        let m = menu(1, false, Some("Remote Locations are read-only"));
        let items = items(&m);
        assert!(items.contains(&("Move to Trash…", false)));
        assert!(items.contains(&("Sync this folder", false)));
        let why: Vec<String> = m
            .lines()
            .into_iter()
            .filter_map(|l| match l {
                Line::Why(w) => Some(w),
                _ => None,
            })
            .collect();
        assert_eq!(why, [ve_engine::WHOLE_ONLY.to_owned(), "Remote Locations are read-only".to_owned()]);
    }
}
