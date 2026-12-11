//! The Explorer's context menu, built per list.

use gpui_kit::component::menu::PopupMenu;
use gpui_kit::{App, Window};
use std::rc::Rc;
use ve_core::EntryId;

/// Builds a list's context menu from the Entries it has selected and the one last clicked.
pub type MenuFn = Rc<dyn Fn(PopupMenu, Vec<EntryId>, Option<EntryId>, &mut Window, &mut App) -> PopupMenu>;
