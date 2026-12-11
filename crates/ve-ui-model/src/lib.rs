//! What the View Everything window does that needs no UI toolkit: the Overview's answers, the Trash's size, formats,
//! Settings, Locations, the Treemap's layout and hit-testing, the selection model, the Launcher's
//! shortcut text, the Remote dialog's fields and the updater. Every window (gpui-kit's `ve-app`,
//! Rune's `ve-ui`) uses this one copy and draws it its own way.

pub mod agent_notice;
pub mod autostart;
pub mod compare;
pub mod dashboard_summary;
pub mod entry_actions;
pub mod export;
pub mod format;
pub mod hotkey;
pub mod inspected;
pub mod locations;
pub mod remote_form;
pub mod scope;
pub mod selection;
pub mod settings;
pub mod trace;
pub mod trash;
pub mod treemap;
#[cfg(feature = "updater")]
pub mod update;

/// The app's name as people read it (the binary and data folders stay `view-everything`).
pub const APP_NAME: &str = "View Everything";

/// The app id: its windows' Wayland app id, the name of its packaged desktop file
/// (`<APP_ID>.desktop`, which the desktop matches windows and portal requests against), and who
/// the GlobalShortcuts portal is told the app is.
pub const APP_ID: &str = "io.github.hawasman.view-everything";
