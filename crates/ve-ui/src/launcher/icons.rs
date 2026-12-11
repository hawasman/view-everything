//! What each Launcher row shows before its name: a program its own icon, from its desktop entry
//! (`Icon=`, a name the icon theme resolves or a file), its Flatpak id or its Steam app id; a
//! folder the folder glyph; a file the glyph of its Category. A program whose icon the theme does
//! not have shows the program glyph.
//!
//! [`of`] reads desktop entries, so it runs off the UI thread, with the search.

use std::path::{Path, PathBuf};

use rune::Icon;
use ve_core::{Category, CategoryMap};
use ve_engine::launch::{Kind, Launch, Match};

/// Where a row's icon comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A name the icon theme resolves (`firefox`, `org.gnome.Maps`, `steam_icon_620`); the glyph
    /// stands in when the theme has none.
    Themed {
        name: String,
        fallback: Glyph,
    },
    /// An icon file a desktop entry names by its path.
    File {
        path: PathBuf,
        fallback: Glyph,
    },
    Glyph(Glyph),
}

/// The window's own icons, drawn in the row's ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Program,
    Folder,
    Category(Category),
}

/// The icon of `m`. `categories` places a file in its Category by its name.
pub fn of(m: &Match, categories: &CategoryMap) -> Source {
    let Some(launch) = &m.launch else {
        return Source::Glyph(match m.kind {
            Kind::Folder => Glyph::Folder,
            Kind::Program => Glyph::Program,
            Kind::File => Glyph::Category(categories.of_name(&m.name)),
        });
    };
    let fallback = Glyph::Program;
    match launch {
        Launch::Flatpak(id) => Source::Themed {
            name: id.clone(),
            fallback,
        },
        // Steam installs each game's icon into hicolor under this name.
        Launch::Steam(id) => Source::Themed {
            name: format!("steam_icon_{id}"),
            fallback,
        },
        Launch::DesktopEntry(path) => match std::fs::read_to_string(path).ok().as_deref().and_then(desktop_icon) {
            Some(icon) if Path::new(icon).is_absolute() => Source::File {
                path: PathBuf::from(icon),
                fallback,
            },
            Some(icon) => Source::Themed {
                name: icon.to_owned(),
                fallback,
            },
            None => Source::Glyph(fallback),
        },
    }
}

/// The `Icon` key of a desktop entry's `[Desktop Entry]` group.
fn desktop_icon(text: &str) -> Option<&str> {
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry
            && let Some((key, value)) = line.split_once('=')
            && key.trim_end() == "Icon"
        {
            let value = value.trim();
            return (!value.is_empty()).then_some(value);
        }
    }
    None
}

/// The glyph's drawing.
pub fn glyph(g: Glyph) -> &'static Icon {
    match g {
        Glyph::Program => &PROGRAM,
        Glyph::Folder => &FOLDER,
        Glyph::Category(c) => match c {
            Category::Video => &VIDEO,
            Category::Image => &IMAGE,
            Category::Audio => &AUDIO,
            Category::Archive => &ARCHIVE,
            Category::Code => &CODE,
            Category::Document => &DOCUMENT,
            Category::Executable => &EXECUTABLE,
            Category::Other => &FILE,
        },
    }
}

/// A 24-unit outline drawing in the row's ink.
macro_rules! outline {
    ($name:ident, $id:literal, $body:literal) => {
        static $name: Icon = Icon {
            name: $id,
            view: 24.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };
    };
}

outline!(
    PROGRAM,
    "ve-launcher-program",
    r#"<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M2 9h20M6 6.5h.01M9 6.5h.01"/>"#
);
outline!(
    FOLDER,
    "ve-launcher-folder",
    r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
);
outline!(
    FILE,
    "ve-launcher-file",
    r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"#
);
outline!(
    DOCUMENT,
    "ve-launcher-document",
    r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4M16 13H8M16 17H8M10 9H8"/>"#
);
outline!(
    IMAGE,
    "ve-launcher-image",
    r#"<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21"/>"#
);
outline!(
    VIDEO,
    "ve-launcher-video",
    r#"<rect x="2" y="6" width="14" height="12" rx="2"/><path d="m22 8-6 4 6 4V8Z"/>"#
);
outline!(
    AUDIO,
    "ve-launcher-audio",
    r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#
);
outline!(
    ARCHIVE,
    "ve-launcher-archive",
    r#"<rect x="2" y="3" width="20" height="5" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4"/>"#
);
outline!(CODE, "ve-launcher-code", r#"<path d="m16 18 6-6-6-6M8 6l-6 6 6 6"/>"#);
outline!(EXECUTABLE, "ve-launcher-executable", r#"<path d="m4 17 6-6-6-6M12 19h8"/>"#);

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: Kind, name: &str) -> Match {
        Match {
            kind,
            name: name.into(),
            path: PathBuf::from("/home/me").join(name),
            offline: false,
            remote: false,
            launch: None,
        }
    }

    fn program(launch: Launch) -> Match {
        Match {
            launch: Some(launch),
            ..entry(Kind::Program, "Maps")
        }
    }

    #[test]
    fn entries_show_the_folder_glyph_or_their_categorys() {
        let map = CategoryMap::builtin();
        assert_eq!(of(&entry(Kind::Folder, "Pictures"), &map), Source::Glyph(Glyph::Folder));
        assert_eq!(
            of(&entry(Kind::File, "report.pdf"), &map),
            Source::Glyph(Glyph::Category(Category::Document))
        );
        assert_eq!(
            of(&entry(Kind::File, "holiday.mkv"), &map),
            Source::Glyph(Glyph::Category(Category::Video))
        );
        assert_eq!(
            of(&entry(Kind::File, "notes"), &map),
            Source::Glyph(Glyph::Category(Category::Other))
        );
    }

    #[test]
    fn a_program_asks_the_theme_for_its_own_icon_with_the_program_glyph_behind_it() {
        let dir = std::env::temp_dir().join(format!("ve-launcher-icons-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let named = dir.join("maps.desktop");
        std::fs::write(
            &named,
            "[Desktop Action new]\nIcon=wrong\n[Desktop Entry]\nName=Maps\nIcon = org.gnome.Maps \nExec=gnome-maps\n",
        )
        .unwrap();
        let by_path = dir.join("tool.desktop");
        // Absolute on every platform (`/opt/...` is not on Windows).
        let icon_file = dir.join("icon.png");
        std::fs::write(&by_path, format!("[Desktop Entry]\nIcon={}\n", icon_file.display())).unwrap();
        let none = dir.join("bare.desktop");
        std::fs::write(&none, "[Desktop Entry]\nExec=bare\n").unwrap();
        let map = CategoryMap::builtin();
        let fallback = Glyph::Program;

        assert_eq!(
            of(&program(Launch::DesktopEntry(named)), &map),
            Source::Themed {
                name: "org.gnome.Maps".into(),
                fallback
            }
        );
        assert_eq!(
            of(&program(Launch::DesktopEntry(by_path)), &map),
            Source::File {
                path: icon_file,
                fallback
            }
        );
        assert_eq!(of(&program(Launch::DesktopEntry(none)), &map), Source::Glyph(fallback));
        assert_eq!(
            of(&program(Launch::DesktopEntry(dir.join("gone.desktop"))), &map),
            Source::Glyph(fallback)
        );
        assert_eq!(
            of(&program(Launch::Flatpak("org.gnome.Maps".into())), &map),
            Source::Themed {
                name: "org.gnome.Maps".into(),
                fallback
            }
        );
        assert_eq!(
            of(&program(Launch::Steam("620".into())), &map),
            Source::Themed {
                name: "steam_icon_620".into(),
                fallback
            }
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
