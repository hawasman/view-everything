//! Export to CSV. The window has no Save dialog (Rune's needs its `native-file-dialog` feature,
//! which this build leaves out), so the file goes to the Downloads folder (else home) under a name
//! no file there has yet, and the note says where.

use std::io::Write;
use std::path::{Path, PathBuf};

use ve_core::EntryId;
use ve_engine::Engine;
use ve_engine::format::counted;

/// Writes `ids` (or the flat list of the current View) largest first, and says how it went.
/// Takes the Index's read lock: call it off the UI thread.
pub fn write(engine: &Engine, ids: Option<Vec<EntryId>>) -> String {
    let Some(view) = engine.shared.view.lock().clone() else {
        return "Nothing to export yet.".to_owned();
    };
    let categories = ve_ui_model::settings::load_categories().unwrap_or_else(|_| ve_core::CategoryMap::builtin());
    let (name, ids) = match ids {
        Some(mut ids) => {
            let index = engine.shared.index.read();
            ids.sort_by_key(|&id| std::cmp::Reverse(view.filter.totals(&index, id).on_disk));
            ("view-everything-selection", ids)
        }
        None => ("view-everything", view.flat.to_vec()),
    };
    let path = free_name(&folder(), name);
    let written = (|| {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&path)?);
        ve_core::export::write_csv(&mut out, &engine.shared.index.read(), &view.filter, &categories, &ids)?;
        out.flush()
    })();
    match written {
        Ok(()) => format!("Exported {} to {}", counted(ids.len() as u64, "row"), path.display()),
        Err(e) => format!("Could not export to {}: {e}", path.display()),
    }
}

/// The Downloads folder, else the home folder, else the working folder.
fn folder() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let downloads = std::env::var_os("XDG_DOWNLOAD_DIR")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join("Downloads")))
        .filter(|d| d.is_dir());
    downloads.or(home).unwrap_or_else(|| PathBuf::from("."))
}

/// `dir/name.csv`, or `name (2).csv` and on when that is taken.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    (1..)
        .map(|n| match n {
            1 => dir.join(format!("{name}.csv")),
            n => dir.join(format!("{name} ({n}).csv")),
        })
        .find(|p| !p.exists())
        .expect("some name is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_the_next_number() {
        let dir = std::env::temp_dir().join(format!("ve-ui-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "x"), dir.join("x.csv"));
        std::fs::write(dir.join("x.csv"), "").unwrap();
        std::fs::write(dir.join("x (2).csv"), "").unwrap();
        assert_eq!(free_name(&dir, "x"), dir.join("x (3).csv"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
