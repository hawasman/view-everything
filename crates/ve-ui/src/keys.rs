//! The window's own keys. Each becomes a window command (`ve_engine::ui`) or one of the two
//! things a key does that no command does (focus the Query box, Esc), so a key and `ve ui`
//! change the window the same way.

use rune::{Key, KeyEvent, Tx};
use ve_engine::ui::{Command, Page};

use crate::commands;
use crate::state::State;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Run(Command),
    /// `/`: the Query box takes the keys.
    FocusQuery,
    /// Esc: see [`commands::escape`].
    Escape,
}

/// What `event` does, if it is one of the window's keys. `text_focused`: a text field has the
/// keyboard, so `/` is a character to type there.
pub fn action(event: &KeyEvent, text_focused: bool) -> Option<Action> {
    match &event.key {
        Key::Escape => Some(Action::Escape),
        Key::Text(t) if t == "/" && !text_focused && !event.mods.cmd && !event.mods.alt => Some(Action::FocusQuery),
        Key::Command(c) if !event.mods.shift && !event.mods.alt => Page::ALL
            .into_iter()
            .find(|page| page.key().is_some_and(|k| k.starts_with(*c) && k.len() == c.len_utf8()))
            .map(|page| Action::Run(Command::Open(page))),
        _ => None,
    }
}

/// How the rail names the chord for a page's `key`: Cmd on macOS, Ctrl elsewhere.
pub fn chord(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

/// `App::on_key_capture`: runs the window's keys before any field or control sees them.
/// Returns whether the key was the window's.
pub fn capture(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if crate::pages::settings::capture_shortcut(s, event, tx) {
        return true;
    }
    // An open dialog or menu makes the window behind it inert, its keys too: Rune's modal routing
    // comes after this capture hook, so the window's keys stand aside here and the modal takes
    // Esc, Tab, Space and Return itself.
    if modal_open(s) {
        return false;
    }
    let Some(action) = action(event, tx.text_focused()) else {
        return false;
    };
    match action {
        Action::Run(command) => commands::run(s, command).is_ok(),
        Action::FocusQuery => {
            s.query.focused = true;
            true
        }
        Action::Escape => commands::escape(s),
    }
}

/// Whether a modal dialog or menu is open: the ones `ve ui status` lists, and Settings' Remote.
fn modal_open(s: &State) -> bool {
    s.actions.is_open()
        || s.browse.saved.is_some()
        || s.cleaner.open_dialog().is_some()
        || s.work.open_dialog().is_some()
        || s.settings.remote.open
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn key(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    fn ctrl() -> Mods {
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        }
    }

    #[test]
    fn ctrl_digits_open_the_pages_that_have_a_key() {
        let open = |c| action(&key(Key::Command(c), ctrl()), false);
        assert_eq!(open('1'), Some(Action::Run(Command::Open(Page::Overview))));
        assert_eq!(open('2'), Some(Action::Run(Command::Open(Page::Browse))));
        assert_eq!(open('3'), Some(Action::Run(Command::Open(Page::Work))));
        assert_eq!(open('4'), None);
        assert_eq!(open('a'), None);
    }

    #[test]
    fn slash_focuses_the_query_unless_a_field_takes_it() {
        let slash = key(Key::Text("/".into()), Mods::default());
        assert_eq!(action(&slash, false), Some(Action::FocusQuery));
        assert_eq!(action(&slash, true), None);
    }

    #[test]
    fn escape_is_always_the_windows() {
        let esc = key(Key::Escape, Mods::default());
        assert_eq!(action(&esc, true), Some(Action::Escape));
        assert_eq!(action(&esc, false), Some(Action::Escape));
    }

    #[test]
    fn an_open_dialog_leaves_every_key_to_it() {
        let mut s = State::default();
        s.settings.remote.open = true;
        assert!(modal_open(&s));
        s.settings.remote.open = false;
        assert!(!modal_open(&s));
    }
}
