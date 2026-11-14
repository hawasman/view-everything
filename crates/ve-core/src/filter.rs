use crate::bits::BitSet;
use crate::index::{EntryId, Index, NameReader};
use crate::owner::OwnerId;
use crate::query::{Candidate, Query};
use rayon::prelude::*;
use std::collections::HashSet;

/// Sizes and file count summed over counted Entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub logical: u64,
    pub on_disk: u64,
    pub files: u64,
}

impl Totals {
    pub fn add(&mut self, other: Totals) {
        self.logical += other.logical;
        self.on_disk += other.on_disk;
        self.files += other.files;
    }
}

/// The result of applying a Query (or none) to an Index: which Entries match, and every
/// folder's Filtered Size.
///
/// A file counts when it matches the Query, or when it sits inside a matching folder and is not
/// excluded by one of the Query's negated terms. With no Query every file counts, so Filtered
/// Size equals Folder Size. A hard-linked file counts once per Volume.
pub struct Filter {
    generation: u64,
    matched: BitSet,
    counted: BitSet,
    shown: BitSet,
    folders: Vec<Totals>,
    /// Hard links to a file already counted through another link.
    repeated_links: BitSet,
}

impl Filter {
    pub fn compute(index: &Index, query: Option<&Query>) -> Filter {
        Self::compute_until(index, query, &|| false).expect("never cancelled")
    }

    /// Like [`Filter::compute`], but gives up with `None` as soon as `cancelled` says so; it is
    /// polled between chunks of work, so a superseded Query stops costing time.
    pub fn compute_until(index: &Index, query: Option<&Query>, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<Filter> {
        let n = index.capacity();
        let matched = match query {
            None => BitSet::full(n),
            Some(query) => match_all(index, query, cancelled)?,
        };
        let mut counted = BitSet::new(n);
        let mut shown = BitSet::new(n);
        let mut repeated_links = BitSet::new(n);
        let mut folders = vec![Totals::default(); index.folder_slots()];
        let mut scratch = PathScratch::default();
        let mut visited = 0usize;

        for (_, volume) in index.volumes() {
            let mut seen_links = HashSet::new();
            let mut folders_preorder = Vec::new();
            let mut stack = vec![(volume.root, false)];
            while let Some((dir, inherited)) = stack.pop() {
                visited += 1;
                if visited.is_multiple_of(4096) && cancelled() {
                    return None;
                }
                folders_preorder.push(dir);
                let captured = inherited || (query.is_some() && matched.contains(dir.index()));
                let dir_slot = index.folder_slot(dir).expect("only folders are stacked");
                for child in index.children(dir) {
                    if index.is_dir(child) {
                        stack.push((child, captured));
                        continue;
                    }
                    let counts = matched.contains(child.index())
                        || (captured && query.is_none_or(|q| q.passes_exclusions(&candidate(index, q, child, &mut scratch))));
                    if !counts {
                        continue;
                    }
                    counted.insert(child.index());
                    shown.insert(child.index());
                    if index.is_hardlinked(child) && !seen_links.insert(index.key(child)) {
                        repeated_links.insert(child.index());
                        continue;
                    }
                    folders[dir_slot].add(Totals {
                        logical: index.logical(child),
                        on_disk: index.on_disk(child),
                        files: 1,
                    });
                }
            }
            for &dir in folders_preorder.iter().rev() {
                let slot = index.folder_slot(dir).expect("folder");
                if matched.contains(dir.index()) || folders[slot].files > 0 {
                    shown.insert(dir.index());
                }
                if let Some(parent) = index.parent(dir) {
                    let parent_slot = index.folder_slot(parent).expect("folder");
                    let totals = folders[slot];
                    folders[parent_slot].add(totals);
                    if shown.contains(dir.index()) {
                        shown.insert(parent.index());
                    }
                }
            }
            if query.is_none() {
                shown.insert(volume.root.index());
            }
        }

        Some(Filter {
            generation: index.generation(),
            matched,
            counted,
            shown,
            folders,
            repeated_links,
        })
    }

    /// The Index generation this Filter was computed from.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Filtered Size of a folder, or the counted size of a file.
    pub fn totals(&self, index: &Index, id: EntryId) -> Totals {
        match index.folder_slot(id) {
            Some(slot) => self.folders.get(slot).copied().unwrap_or_default(),
            None if self.counted.contains(id.index()) => Totals {
                logical: index.logical(id),
                on_disk: index.on_disk(id),
                files: 1,
            },
            None => Totals::default(),
        }
    }

    /// Whether the Entry belongs in the folder tree under this Filter.
    pub fn is_shown(&self, id: EntryId) -> bool {
        self.shown.contains(id.index())
    }

    /// Whether the Entry itself matches the Query.
    pub fn is_matched(&self, id: EntryId) -> bool {
        self.matched.contains(id.index())
    }

    /// Whether the file counts toward Filtered Sizes.
    pub fn is_counted(&self, id: EntryId) -> bool {
        self.counted.contains(id.index())
    }

    /// Whether the file is a hard link to a file already counted through another link, so it
    /// adds nothing to Filtered Sizes.
    pub fn is_repeated_link(&self, id: EntryId) -> bool {
        self.repeated_links.contains(id.index())
    }

    /// Entries that match the Query themselves, live or not; callers skip removed ones.
    pub fn matched(&self) -> &BitSet {
        &self.matched
    }
}

/// Scratch for building match paths: entries of one folder (the usual run of ids) share the
/// folder's path, so it is written once and only the name changes. The folder's Owner and
/// whether its Volume is offline are remembered the same way.
#[derive(Default)]
struct PathScratch {
    path: String,
    chain: Vec<EntryId>,
    /// The parent of the Entry whose path `path` holds, and how much of `path` is the parent's
    /// path plus separator.
    base: Option<(EntryId, usize)>,
    /// A folder and its Owner, for the Entries beneath it.
    owner: Option<(EntryId, Option<OwnerId>)>,
    /// A folder and whether it is on an Offline Volume, for the Entries beneath it.
    offline: Option<(EntryId, bool)>,
    /// Names are read through this, so matching allocates nothing per Entry.
    names: NameReader,
    /// The names of a folder's children, one after another.
    child_names: String,
}

/// Whether `id` is on an Offline Volume: a Volume not mounted now. Remotes are never offline.
fn on_offline_volume(index: &Index, id: EntryId, scratch: &mut PathScratch) -> bool {
    let of = |id| {
        index
            .volume_of(id)
            .and_then(|v| index.volume(v))
            .is_some_and(|v| !v.online && !v.is_remote())
    };
    let Some(parent) = index.parent(id) else {
        return of(id);
    };
    match scratch.offline {
        Some((folder, offline)) if folder == parent => offline,
        _ => {
            let offline = of(parent);
            scratch.offline = Some((parent, offline));
            offline
        }
    }
}

/// The Owner of `id`: its own root's, or its parent's remembered one.
fn owner_of(index: &Index, id: EntryId, scratch: &mut PathScratch) -> Option<OwnerId> {
    if let Some(own) = index.owner_root_at(id) {
        return Some(own);
    }
    let parent = index.parent(id)?;
    match scratch.owner {
        Some((folder, owner)) if folder == parent => owner,
        _ => {
            let owner = index.owner_of(parent).map(|(_, o)| o);
            scratch.owner = Some((parent, owner));
            owner
        }
    }
}

fn candidate<'a>(index: &'a Index, query: &Query, id: EntryId, scratch: &'a mut PathScratch) -> Candidate<'a> {
    let owner = if query.needs_owner() {
        owner_of(index, id, scratch).map(|o| {
            let owner = index.owner(o);
            (owner.kind, owner.name.as_str())
        })
    } else {
        None
    };
    let offline = query.needs_offline() && on_offline_volume(index, id, scratch);
    let PathScratch {
        path: buf,
        chain,
        base,
        names,
        child_names,
        ..
    } = scratch;
    let path = if query.needs_path() {
        let parent = index.parent(id);
        match (parent, *base) {
            (Some(p), Some((last, at))) if p == last => {
                buf.truncate(at);
                buf.push_str(index.name_in(id, names));
            }
            _ => {
                index.write_match_path(id, buf, chain);
                *base = parent.map(|p| (p, buf.len() - index.name_in(id, names).len()));
            }
        }
        Some(buf.as_str())
    } else {
        None
    };
    let children = if query.needs_children() && index.is_dir(id) {
        child_names.clear();
        let mut ends = Vec::new();
        for child in index.children(id) {
            index.push_name(child, child_names);
            ends.push(child_names.len());
        }
        let text: &'a str = child_names;
        let mut start = 0;
        ends.into_iter()
            .map(|end| {
                let name = &text[start..end];
                start = end;
                name
            })
            .collect()
    } else {
        Vec::new()
    };
    Candidate {
        name: index.name_in(id, names),
        path,
        is_dir: index.is_dir(id),
        logical: index.logical(id),
        modified: index.modified(id),
        created: index.created(id),
        depth: if query.needs_depth() { index.depth(id) } else { 0 },
        children,
        duplicate: query.needs_duplicates() && query.has_duplicate(id.index()),
        cleanable: query.needs_cleanables() && query.is_cleanable(id.index()),
        offline,
        owner,
    }
}

fn match_all(index: &Index, query: &Query, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<BitSet> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let n = index.capacity();
    const WORDS_PER_TASK: usize = 64;
    let mut words = vec![0u64; n.div_ceil(64)];
    let stopped = AtomicBool::new(false);
    words
        .par_chunks_mut(WORDS_PER_TASK)
        .enumerate()
        .for_each_init(PathScratch::default, |scratch, (task, chunk)| {
            if stopped.load(Ordering::Relaxed) {
                return;
            }
            if task.is_multiple_of(16) && cancelled() {
                stopped.store(true, Ordering::Relaxed);
                return;
            }
            let first = task * WORDS_PER_TASK * 64;
            for (w, word) in chunk.iter_mut().enumerate() {
                for bit in 0..64 {
                    let i = first + w * 64 + bit;
                    if i >= n {
                        return;
                    }
                    let id = EntryId(i as u32);
                    if index.is_live(id) && query.matches(&candidate(index, query, id, scratch)) {
                        *word |= 1 << bit;
                    }
                }
            }
        });
    (!stopped.load(Ordering::Relaxed)).then(|| BitSet::from_words(words, n))
}
