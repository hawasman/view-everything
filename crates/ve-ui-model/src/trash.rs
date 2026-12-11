//! How much the system's Trash holds, as the Overview's Trash figure tells it.

/// Bytes and items the trash currently holds, or `None` where the platform can't tell. Reads
/// the trash folders: call it off the UI thread.
pub fn size() -> Option<(u64, u64)> {
    platform::size()
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::path::Path;

    pub fn size() -> Option<(u64, u64)> {
        let folders = trash::os_limited::trash_folders().ok()?;
        // The `files` folders' own blocks don't count: an empty Trash holds 0 bytes.
        let items = folders
            .iter()
            .flat_map(|folder| std::fs::read_dir(folder.join("files")).into_iter().flatten().flatten());
        Some(items.fold((0, 0), |(bytes, count), entry| (bytes + on_disk_size(&entry.path()), count + 1)))
    }

    fn on_disk_size(path: &Path) -> u64 {
        use std::os::unix::fs::MetadataExt;
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return 0;
        };
        let own = metadata.blocks() * 512;
        if !metadata.is_dir() {
            return own;
        }
        let children = std::fs::read_dir(path).into_iter().flatten().flatten();
        own + children.map(|entry| on_disk_size(&entry.path())).sum::<u64>()
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};

    pub fn size() -> Option<(u64, u64)> {
        let mut info = SHQUERYRBINFO {
            cbSize: size_of::<SHQUERYRBINFO>() as u32,
            i64Size: 0,
            i64NumItems: 0,
        };
        // SAFETY: a null root path queries every drive's recycle bin; `info` is a valid,
        // correctly sized out-parameter.
        let result = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
        (result == 0).then_some((info.i64Size as u64, info.i64NumItems as u64))
    }
}

#[cfg(target_os = "macos")]
mod platform {
    /// macOS offers no supported way to list the Trash from another app.
    pub fn size() -> Option<(u64, u64)> {
        None
    }
}
