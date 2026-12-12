//! The Launcher's global shortcut as text: read, shown, and turned into what the desktop is
//! asked for (the GlobalShortcuts portal's trigger, or the key grabbed directly).

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use std::fmt;

/// The shortcut a new settings file starts with: one the major desktops leave free. Not
/// Alt+Space, which KDE gives KRunner (and so keeps from us even when it stores our binding),
/// GNOME and Windows the window menu, Raycast and Alfred on macOS. On macOS Ctrl+Option+Space
/// cycles input sources, so there it is Shift+Command+Space. A saved shortcut stays as saved.
#[cfg(not(target_os = "macos"))]
pub const DEFAULT: &str = "Ctrl+Alt+Space";
#[cfg(target_os = "macos")]
pub const DEFAULT: &str = "Shift+Super+Space";

/// What a shortcut text names: modifiers and one key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    ctrl: bool,
    alt: bool,
    shift: bool,
    /// The Windows, Command or Meta key.
    logo: bool,
    key: Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Letter(u8),
    Digit(u8),
    F(u8),
    Space,
    Enter,
    Tab,
}

impl Keys {
    /// Reads text such as `Alt+Space` or `ctrl+shift+k`: `+`-separated, any case.
    pub fn parse(text: &str) -> Result<Keys, String> {
        let mut keys = Keys {
            ctrl: false,
            alt: false,
            shift: false,
            logo: false,
            key: Key::Space,
        };
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            let lower = part.to_ascii_lowercase();
            let flag = match lower.as_str() {
                "ctrl" | "control" => &mut keys.ctrl,
                "alt" | "option" => &mut keys.alt,
                "shift" => &mut keys.shift,
                "super" | "meta" | "win" | "logo" | "cmd" | "command" => &mut keys.logo,
                _ => {
                    if key.is_some() {
                        return Err(format!(
                            "“{text}” names more than one key; use one key with modifiers, e.g. Alt+Space"
                        ));
                    }
                    key = Some(Self::key(&lower).ok_or_else(|| {
                        if part.is_empty() {
                            format!("“{text}” has an empty part")
                        } else {
                            format!("“{part}” is not a key this shortcut can use: a letter, digit, F1–F24, Space, Enter or Tab")
                        }
                    })?);
                    continue;
                }
            };
            *flag = true;
        }
        keys.key = key.ok_or_else(|| format!("“{text}” names no key, e.g. Alt+Space"))?;
        let modified = keys.ctrl || keys.alt || keys.shift || keys.logo;
        if !modified && !matches!(keys.key, Key::F(_)) {
            return Err(format!(
                "“{text}” needs Ctrl, Alt, Shift or Super, or it would take the key from typing"
            ));
        }
        Ok(keys)
    }

    fn key(lower: &str) -> Option<Key> {
        let bytes = lower.as_bytes();
        match lower {
            "space" => return Some(Key::Space),
            "enter" | "return" => return Some(Key::Enter),
            "tab" => return Some(Key::Tab),
            _ => {}
        }
        if let [b] = bytes {
            return match b {
                b'a'..=b'z' => Some(Key::Letter(*b)),
                b'0'..=b'9' => Some(Key::Digit(*b)),
                _ => None,
            };
        }
        let n: u8 = lower.strip_prefix('f')?.parse().ok()?;
        (1..=24).contains(&n).then_some(Key::F(n))
    }

    /// The trigger as the XDG shortcuts specification writes it, for the portal.
    pub fn portal_trigger(&self) -> String {
        let mut text = String::new();
        for (on, name) in [(self.ctrl, "CTRL"), (self.alt, "ALT"), (self.shift, "SHIFT"), (self.logo, "LOGO")] {
            if on {
                text.push_str(name);
                text.push('+');
            }
        }
        match self.key {
            Key::Letter(b) | Key::Digit(b) => text.push(b as char),
            Key::F(n) => text.push_str(&format!("F{n}")),
            Key::Space => text.push_str("space"),
            Key::Enter => text.push_str("Return"),
            Key::Tab => text.push_str("Tab"),
        }
        text
    }

    pub fn hot_key(&self) -> HotKey {
        let mut mods = Modifiers::empty();
        for (on, m) in [
            (self.ctrl, Modifiers::CONTROL),
            (self.alt, Modifiers::ALT),
            (self.shift, Modifiers::SHIFT),
            (self.logo, Modifiers::META),
        ] {
            if on {
                mods |= m;
            }
        }
        // The W3C UI Events code names, which `Code` parses.
        let name = match self.key {
            Key::Letter(b) => format!("Key{}", b.to_ascii_uppercase() as char),
            Key::Digit(b) => format!("Digit{}", b as char),
            Key::F(n) => format!("F{n}"),
            Key::Space => "Space".to_owned(),
            Key::Enter => "Enter".to_owned(),
            Key::Tab => "Tab".to_owned(),
        };
        let code = name.parse::<Code>().expect("every Key names a Code");
        HotKey::new(Some(mods), code)
    }
}

/// The shortcut as Settings shows it, e.g. `Ctrl+Alt+K`.
impl fmt::Display for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.logo, "Super")] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            Key::Letter(b) => write!(f, "{}", b.to_ascii_uppercase() as char),
            Key::Digit(b) => write!(f, "{}", b as char),
            Key::F(n) => write!(f, "F{n}"),
            Key::Space => f.write_str("Space"),
            Key::Enter => f.write_str("Enter"),
            Key::Tab => f.write_str("Tab"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Keys;

    #[test]
    fn shortcut_text_reads_in_any_case_and_shows_in_one_spelling() {
        let keys = Keys::parse(" alt + space ").unwrap();
        assert_eq!(keys.to_string(), "Alt+Space");
        assert_eq!(keys.portal_trigger(), "ALT+space");
        let keys = Keys::parse("Shift+CONTROL+k").unwrap();
        assert_eq!(keys.to_string(), "Ctrl+Shift+K");
        assert_eq!(keys.portal_trigger(), "CTRL+SHIFT+k");
        assert_eq!(Keys::parse("F12").unwrap().to_string(), "F12");
        assert_eq!(Keys::parse("super+return").unwrap().to_string(), "Super+Enter");
    }

    #[test]
    fn shortcut_text_without_one_usable_key_is_refused() {
        // A bare letter would be taken from typing everywhere.
        assert!(Keys::parse("k").is_err());
        assert!(Keys::parse("Alt").is_err());
        assert!(Keys::parse("Alt+K+L").is_err());
        assert!(Keys::parse("Alt+F25").is_err());
        assert!(Keys::parse("Alt+Escape").is_err());
        assert!(Keys::parse("Alt+").is_err());
    }
}
