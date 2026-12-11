//! Remotes: storage reached over a network protocol, read-only. Each kind has its own module
//! ([`crate::ssh`], [`crate::s3`], [`crate::ftp`], [`crate::webdav`], [`crate::azure`]) that
//! implements `Protocol` for it; the two `match`es below are the only ones over the kinds here.

pub use crate::s3::{read_secret, store_secret};
use crate::{Progress, SharedIndex};
use std::collections::HashMap;
use std::io;
use std::sync::atomic::Ordering;
use ve_core::{EntryId, EntryMeta, Remote, SyncState, VolumeId};

/// What one Remote kind does over the network, implemented in the kind's module.
pub(crate) trait Protocol {
    /// Brings the Remote's Entries up to date with what its server lists now.
    fn sync(&self, index: &SharedIndex, volume: VolumeId, progress: &Progress) -> io::Result<()>;

    /// Connects and opens the folder (or lists one key of the bucket) without touching the
    /// Index. `secret` is one typed in but not stored yet; `None` uses the one in the OS keyring.
    fn check(&self, secret: Option<&str>) -> io::Result<()>;

    /// Deletes the secret kept in the OS keyring for the Remote, if the kind keeps one.
    fn forget_secret(&self) {}

    /// Whether one folder can be listed alone, without the rest of the Remote.
    fn syncs_folders(&self) -> bool {
        false
    }

    /// Brings the folder `dir`, and what is below it, up to date without listing the rest.
    fn sync_folder(&self, _index: &SharedIndex, _dir: EntryId, _progress: &Progress) -> io::Result<()> {
        Err(synced_whole())
    }
}

/// The Protocol of a Remote's kind.
fn protocol(remote: &Remote) -> &dyn Protocol {
    match remote {
        Remote::Ssh(r) => r,
        Remote::S3(r) => r,
        Remote::Ftp(r) => r,
        Remote::Webdav(r) => r,
        Remote::Azure(r) => r,
    }
}

/// The Protocol of the kind of Remote a Volume is, if it is a Remote.
fn volume_protocol(state: &SyncState) -> Option<&dyn Protocol> {
    let kind: &dyn Protocol = match state {
        SyncState::Ssh(r) => r,
        SyncState::S3(r) => r,
        SyncState::Ftp(r) => r,
        SyncState::Webdav(r) => r,
        SyncState::Azure(r) => r,
        SyncState::Walk | SyncState::Ntfs { .. } => return None,
    };
    Some(kind)
}

fn synced_whole() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "This Remote can only be synced whole")
}

/// Adds Remotes in `wanted` that the Index lacks and removes Remotes it holds that are no longer
/// wanted. A Remote is always online. Returns the Remotes newly added, to sync now.
pub fn reconcile_remotes(index: &SharedIndex, wanted: &[Remote]) -> Vec<VolumeId> {
    let mut index = index.write();
    let known: Vec<_> = index.volumes().filter_map(|(id, v)| Some((id, v.remote()?))).collect();
    for (id, remote) in &known {
        if wanted.contains(remote) {
            let mount = index.volume(*id).map(|v| v.mount.clone());
            index.set_mount(*id, mount.as_deref());
        } else {
            index.remove_volume(*id);
        }
    }
    wanted
        .iter()
        .filter(|r| !known.iter().any(|(_, k)| k == *r))
        .map(|r| index.add_remote(r))
        .collect()
}

/// Brings a Remote's Entries up to date with what its server lists now.
pub fn sync(index: &SharedIndex, volume: VolumeId, progress: &Progress) -> io::Result<()> {
    let state = {
        let index = index.read();
        let Some(v) = index.volume(volume) else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such Remote"));
        };
        v.sync.clone()
    };
    match volume_protocol(&state) {
        Some(kind) => kind.sync(index, volume, progress),
        None => Err(io::Error::new(io::ErrorKind::InvalidInput, "not a Remote")),
    }
}

/// Connects to `remote` and opens its folder (or lists one key of its bucket) without touching
/// the Index: the Test of the Remote dialog. `secret` is a secret key or password typed in but
/// not stored yet; `None` uses the one kept in the OS keyring, as a sync would.
pub fn check(remote: &Remote, secret: Option<&str>) -> io::Result<()> {
    protocol(remote).check(secret)
}

/// Deletes the secret kept in the OS keyring for `remote`, if its kind keeps one.
pub fn forget_secret(remote: &Remote) {
    protocol(remote).forget_secret();
}

/// Whether the Remote of `volume` can list one folder alone: SSH Remotes can (`find` or SFTP
/// starting at the folder); S3, FTP, WebDAV and Azure Remotes are listed whole.
pub fn can_sync_folder(index: &ve_core::Index, volume: VolumeId) -> bool {
    index
        .volume(volume)
        .and_then(|v| volume_protocol(&v.sync))
        .is_some_and(|kind| kind.syncs_folders())
}

/// Brings the folder `dir` of a Remote, and what is below it, up to date without listing the
/// rest of the Remote, where its kind can ([`can_sync_folder`]).
pub fn sync_folder(index: &SharedIndex, dir: EntryId, progress: &Progress) -> io::Result<()> {
    let state = {
        let index = index.read();
        let Some(volume) = index.volume_with_root(index.root_of(dir)).and_then(|v| index.volume(v)) else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such Remote"));
        };
        volume.sync.clone()
    };
    match volume_protocol(&state) {
        Some(kind) => kind.sync_folder(index, dir, progress),
        None => Err(synced_whole()),
    }
}

/// Applies records to the Index, creating, updating and (at the end) pruning Entries.
///
/// ponytail: a refresh maps every existing Entry by (parent, name) in memory; a stream-diff
/// would need less but the Remotes this is for are one machine's folders.
pub(crate) struct Applier<'a> {
    index: &'a SharedIndex,
    progress: &'a Progress,
    root: EntryId,
    /// Folder path relative to the root -> its Entry. The root is the empty path.
    dirs: HashMap<String, EntryId>,
    /// Entries already in the Index that the listing has not mentioned yet.
    unseen: HashMap<(EntryId, String), EntryId>,
    pub(crate) records: u64,
}

impl<'a> Applier<'a> {
    pub(crate) fn new(index: &'a SharedIndex, root: EntryId, progress: &'a Progress) -> Self {
        let mut dirs = HashMap::from([(String::new(), root)]);
        let mut unseen = HashMap::new();
        {
            let index = index.read();
            let mut stack = vec![(root, String::new())];
            while let Some((dir, path)) = stack.pop() {
                for child in index.children(dir) {
                    unseen.insert((dir, index.name(child).into_owned()), child);
                    if index.is_dir(child) {
                        let p = if path.is_empty() {
                            index.name(child).into_owned()
                        } else {
                            format!("{path}/{}", index.name(child))
                        };
                        dirs.insert(p.clone(), child);
                        stack.push((child, p));
                    }
                }
            }
        }
        Applier {
            index,
            progress,
            root,
            dirs,
            unseen,
            records: 0,
        }
    }

    pub(crate) fn apply(&mut self, batch: &mut Vec<(String, EntryMeta)>) {
        // A cancelled sync writes nothing more; `prune` then keeps every Entry not yet seen.
        if self.progress.cancelled() {
            batch.clear();
            return;
        }
        if batch.is_empty() {
            return;
        }
        let mut index = self.index.write();
        for (path, meta) in batch.drain(..) {
            self.records += 1;
            self.progress.entries.fetch_add(1, Ordering::Relaxed);
            if path.is_empty() {
                index.update(self.root, meta);
                continue;
            }
            let (parent_path, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let Some(&parent) = self.dirs.get(parent_path) else { continue };
            let id = match self.unseen.get(&(parent, name.to_owned())) {
                Some(&id) if index.is_dir(id) == meta.is_dir => {
                    self.unseen.remove(&(parent, name.to_owned()));
                    index.update(id, meta);
                    id
                }
                // A file that became a folder or back: the old Entry is pruned at the end.
                _ => index.insert(parent, name, meta),
            };
            if meta.is_dir {
                self.dirs.insert(path, id);
            }
        }
    }

    /// Removes Entries the listing no longer has.
    pub(crate) fn prune(self) {
        if self.progress.cancelled() {
            return;
        }
        let gone: std::collections::HashSet<EntryId> = self.unseen.values().copied().collect();
        let mut by_parent: HashMap<EntryId, Vec<EntryId>> = HashMap::new();
        let mut index = self.index.write();
        for &id in &gone {
            // An Entry under a removed folder goes with it.
            if let Some(parent) = index.parent(id).filter(|p| !gone.contains(p)) {
                by_parent.entry(parent).or_default().push(id);
            }
        }
        for (parent, ids) in by_parent {
            index.remove_children(parent, &ids);
        }
    }
}
