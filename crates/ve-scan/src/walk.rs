//! The portable sync: walk a Volume's folder tree in parallel and apply every difference to
//! the Index, folder by folder. A freshly added Volume holds only its root, so the same walk is
//! both the first scan and every later Catch-up.

use crate::Progress;
use crate::SharedIndex;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::time::UNIX_EPOCH;
use ve_core::{EntryId, EntryMeta, Index, VolumeId};

/// Metadata of a Volume's mount point, for its root Entry.
pub(crate) fn root_meta(mount: &Path) -> io::Result<EntryMeta> {
    let metadata = fs::metadata(mount)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a folder", mount.display()),
        ));
    }
    Ok(entry_meta(&metadata, || mount.to_path_buf()))
}

pub(crate) fn sync(index: &SharedIndex, volume: VolumeId, progress: &Progress) -> io::Result<()> {
    let (root, mount) = {
        let index = index.read();
        let volume = index
            .volume(volume)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such Volume"))?;
        (volume.root, volume.mount.clone())
    };
    let metadata = fs::metadata(&mount)?;
    index.write().update(root, entry_meta(&metadata, || mount.clone()));
    let walk = Walk {
        index,
        progress,
        device: device(&metadata),
        pausable: true,
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get() * 2).min(32);
    // The walkers run at the priority of the thread that asked for the walk.
    let background = crate::priority::current_thread_lowered();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("ve-scan-{i}"))
        .start_handler(move |_| crate::priority::inherit(background))
        .build()
        .map_err(io::Error::other)?;
    pool.scope(|scope| walk.visit(scope, root, mount));
    Ok(())
}

/// The pool folder walks run on. Not rayon's global pool: a View holds the Index's read lock
/// while its own parallel work runs there, so walkers blocked on the write lock in that pool
/// would starve the View of threads and neither would ever finish.
fn folder_walkers() -> io::Result<&'static rayon::ThreadPool> {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    if let Some(pool) = POOL.get() {
        return Ok(pool);
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(4, |n| n.get()))
        .thread_name(|i| format!("ve-scan-folder-{i}"))
        .build()
        .map_err(io::Error::other)?;
    // Two first walks at once build two pools; the one not kept is dropped.
    Ok(POOL.get_or_init(|| pool))
}

/// Re-walks only the folder `dir` (at `path`) and below, applying every difference to the Index.
pub(crate) fn sync_folder(index: &SharedIndex, dir: EntryId, path: &Path, progress: &Progress) -> io::Result<()> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a folder", path.display()),
        ));
    }
    let pool = folder_walkers()?;
    index.write().update(dir, entry_meta(&metadata, || path.to_path_buf()));
    let walk = Walk {
        index,
        progress,
        device: device(&metadata),
        pausable: false,
    };
    pool.scope(|scope| walk.visit(scope, dir, path.to_path_buf()));
    Ok(())
}

/// Re-lists only the folder `dir` (at `path`): what it holds is made to match the filesystem.
/// A subfolder the Index did not know yet is walked in full; known ones are left to their own
/// changes.
pub(crate) fn sync_dir(index: &SharedIndex, dir: EntryId, path: &Path, progress: &Progress) -> io::Result<()> {
    let metadata = fs::metadata(path)?;
    index.write().update(dir, entry_meta(&metadata, || path.to_path_buf()));
    let walk = Walk {
        index,
        progress,
        device: device(&metadata),
        pausable: false,
    };
    let Some(listing) = walk.list(path) else {
        return Ok(());
    };
    let subfolders = apply(&mut index.write(), dir, listing);
    for (id, os_name) in subfolders {
        if !index.read().has_children(id) {
            folder_walkers()?.scope(|scope| walk.visit(scope, id, path.join(os_name)));
        }
    }
    Ok(())
}

struct Walk<'a> {
    index: &'a SharedIndex,
    progress: &'a Progress,
    /// Entries on another device belong to another Volume and are skipped.
    device: u64,
    /// A whole-Volume walk, which waits while its Task is Paused. A folder's walk (Live
    /// updates, Sync this folder, after a Clean) shares the Progress but never pauses.
    pausable: bool,
}

struct Listed {
    /// The name as the filesystem has it; used to descend.
    os_name: OsString,
    /// The name as the Index stores it (lossy for names that aren't valid Unicode).
    name: String,
    meta: EntryMeta,
}

impl<'a> Walk<'a> {
    fn visit<'s>(&'s self, scope: &rayon::Scope<'s>, dir: EntryId, path: PathBuf) {
        if self.pausable {
            self.progress.wait_while_paused();
        }
        if self.progress.cancelled() {
            return;
        }
        // An unreadable folder keeps what the Index already knows about it: the failure may be
        // passing, and stale is better than silently losing a subtree.
        let Some(listing) = self.list(&path) else {
            return;
        };
        let subfolders = {
            let mut index = self.index.write();
            if !index.is_live(dir) {
                return;
            }
            apply(&mut index, dir, listing)
        };
        for (id, os_name) in subfolders {
            let child = path.join(os_name);
            scope.spawn(move |scope| self.visit(scope, id, child));
        }
    }

    /// The folder's children as the filesystem has them now; `None` if it can't be read.
    fn list(&self, path: &Path) -> Option<Vec<Listed>> {
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(_) => {
                self.progress.unreadable.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        let mut listed = Vec::new();
        for entry in entries.flatten() {
            // The entry can vanish between listing and stat; it simply isn't there.
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if device(&metadata) != self.device {
                continue;
            }
            let os_name = entry.file_name();
            let name = os_name.to_string_lossy().into_owned();
            let meta = entry_meta(&metadata, || entry.path());
            listed.push(Listed { os_name, name, meta });
        }
        self.progress.entries.fetch_add(listed.len() as u64, Ordering::Relaxed);
        Some(listed)
    }
}

/// Makes the Index children of `dir` equal to `listing`. Returns the folders to visit next.
fn apply(index: &mut Index, dir: EntryId, listing: Vec<Listed>) -> Vec<(EntryId, OsString)> {
    let mut existing: HashMap<String, EntryId> = index.children(dir).map(|c| (index.name(c).into_owned(), c)).collect();
    let mut subfolders = Vec::new();
    let mut replaced = Vec::new();
    let mut added = Vec::new();
    for Listed { os_name, name, meta } in listing {
        let id = match existing.remove(&name) {
            Some(id) if index.is_dir(id) == meta.is_dir => {
                index.update(id, meta);
                Some(id)
            }
            Some(id) => {
                replaced.push(id);
                None
            }
            None => None,
        };
        match id {
            Some(id) if meta.is_dir => subfolders.push((id, os_name)),
            Some(_) => {}
            None => added.push((os_name, name, meta)),
        }
    }
    replaced.extend(existing.into_values());
    index.remove_children(dir, &replaced);
    for (os_name, name, meta) in added {
        let id = index.insert(dir, &name, meta);
        if meta.is_dir {
            subfolders.push((id, os_name));
        }
    }
    subfolders
}

/// Index metadata for one filesystem object, without following symlinks. Folders carry no size
/// of their own: Folder Size is the sum of their contents.
/// `path` is only built where the platform needs it (Windows On-disk Size).
fn entry_meta(metadata: &Metadata, path: impl FnOnce() -> PathBuf) -> EntryMeta {
    let is_dir = metadata.is_dir();
    let nanos = |t: std::io::Result<std::time::SystemTime>| {
        t.ok()
            .and_then(|t| match t.duration_since(UNIX_EPOCH) {
                Ok(after) => i64::try_from(after.as_nanos()).ok(),
                Err(before) => i64::try_from(before.duration().as_nanos()).ok().map(|n| -n),
            })
            .unwrap_or(0)
    };
    let mut meta = EntryMeta {
        is_dir,
        modified: nanos(metadata.modified()),
        // Err where the filesystem does not report a birth time: stays 0, unknown.
        created: nanos(metadata.created()),
        ..EntryMeta::default()
    };
    if !is_dir {
        meta.logical = metadata.len();
        fill_platform_meta(&mut meta, metadata, path);
    }
    meta
}

#[cfg(unix)]
fn fill_platform_meta(meta: &mut EntryMeta, metadata: &Metadata, _path: impl FnOnce() -> PathBuf) {
    use std::os::unix::fs::MetadataExt;
    meta.on_disk = metadata.blocks() * 512;
    meta.key = metadata.ino();
    meta.hardlinked = metadata.nlink() > 1;
}

#[cfg(windows)]
fn fill_platform_meta(meta: &mut EntryMeta, metadata: &Metadata, path: impl FnOnce() -> PathBuf) {
    if metadata.file_type().is_symlink() {
        meta.on_disk = 0;
        return;
    }
    let path = path();
    meta.on_disk = crate::platform::windows::on_disk_size(&path).unwrap_or(metadata.len());
    // Without these, every hard link (WinSxS is full of them) would count in full.
    if let Some((file_index, links)) = crate::platform::windows::link_info(&path) {
        meta.key = file_index;
        meta.hardlinked = links > 1;
    }
}

#[cfg(unix)]
fn device(metadata: &Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::dev(metadata)
}

/// Windows has no device number in `std`; folder walks skip junctions and symlinks instead,
/// which is what keeps them on one Volume.
#[cfg(windows)]
fn device(_metadata: &Metadata) -> u64 {
    0
}
