//! Duplicates as the Duplicates page lists them (#95): pairs of folders that share copies of the
//! same files first ("these two folders share 4.2 GB"), then the groups left over as single
//! files, each part largest first.
//!
//! A folder pair is two folders (the copies' parents) holding copies of at least
//! [`MIN_SHARED`] of the same groups. A group whose copies sit in more than [`MAX_FOLDERS`]
//! folders pairs none of them (it would make a pair of each two) and is listed as a file. A group
//! in a pair may be in another pair too; it is listed as a file only when it is in none.

use std::collections::{BTreeMap, HashSet};

use ve_core::{EntryId, Index};
use ve_scan::duplicates::Group;

/// The fewest groups two folders share to be listed as a pair.
pub const MIN_SHARED: usize = 2;
/// A group spread over more folders than this pairs none of them.
pub const MAX_FOLDERS: usize = 8;

/// One group's copies on each side of a folder pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shared {
    /// Logical Size of each copy.
    pub size: u64,
    /// The copies in the pair's first folder, then in its second.
    pub copies: [Vec<EntryId>; 2],
}

/// A row of the Duplicates page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// Two folders holding copies of the same files, ordered by Entry id.
    Folders { folders: [EntryId; 2], shared: Vec<Shared> },
    /// A group no folder pair covers: its live copies.
    Files(Group),
}

impl Item {
    /// What the row is sorted by: for a pair, the bytes the two folders share (one copy of each
    /// group); for a group, the space every copy but one takes.
    pub fn wasted(&self) -> u64 {
        match self {
            Item::Folders { shared, .. } => shared.iter().map(|s| s.size).sum(),
            Item::Files(group) => group.wasted(),
        }
    }

    /// Every copy the row covers.
    pub fn copies(&self) -> Vec<EntryId> {
        match self {
            Item::Folders { shared, .. } => shared.iter().flat_map(|s| s.copies.iter().flatten().copied()).collect(),
            Item::Files(group) => group.files.clone(),
        }
    }
}

/// Arranges `groups` for the page. Copies no longer in the Index are dropped (a group left with
/// fewer than two goes); a group is kept only when `shown` holds for one of its copies (the
/// Query: a group shows whole when any copy counts under it).
pub fn arrange(index: &Index, groups: &[Group], shown: impl Fn(EntryId) -> bool) -> Vec<Item> {
    let live: Vec<Group> = groups
        .iter()
        .map(|g| Group {
            size: g.size,
            files: g.files.iter().copied().filter(|&id| index.is_live(id)).collect(),
        })
        .filter(|g| g.files.len() > 1 && g.files.iter().any(|&id| shown(id)))
        .collect();
    arrange_by(&live, |id| index.parent(id))
}

/// [`arrange`] over groups already filtered, with `folder_of` naming each copy's folder.
pub fn arrange_by(groups: &[Group], folder_of: impl Fn(EntryId) -> Option<EntryId>) -> Vec<Item> {
    // The groups each pair of folders shares, by position in `groups`.
    let mut pairs: BTreeMap<(EntryId, EntryId), Vec<usize>> = BTreeMap::new();
    let mut folders_of: Vec<Vec<(EntryId, EntryId)>> = Vec::with_capacity(groups.len());
    for (at, group) in groups.iter().enumerate() {
        let placed: Vec<(EntryId, EntryId)> = group.files.iter().filter_map(|&id| Some((id, folder_of(id)?))).collect();
        let mut folders: Vec<EntryId> = placed.iter().map(|&(_, f)| f).collect();
        folders.sort_unstable();
        folders.dedup();
        if (2..=MAX_FOLDERS).contains(&folders.len()) {
            for (i, &a) in folders.iter().enumerate() {
                for &b in &folders[i + 1..] {
                    pairs.entry((a, b)).or_default().push(at);
                }
            }
        }
        folders_of.push(placed);
    }

    let mut paired = HashSet::new();
    let mut folder_items = Vec::new();
    for ((a, b), at) in pairs {
        if at.len() < MIN_SHARED {
            continue;
        }
        let shared = at
            .iter()
            .map(|&g| {
                paired.insert(g);
                let side = |folder| folders_of[g].iter().filter(|&&(_, f)| f == folder).map(|&(id, _)| id).collect();
                Shared {
                    size: groups[g].size,
                    copies: [side(a), side(b)],
                }
            })
            .collect();
        folder_items.push(Item::Folders { folders: [a, b], shared });
    }
    let mut file_items: Vec<Item> = (0..groups.len())
        .filter(|g| !paired.contains(g))
        .map(|g| Item::Files(groups[g].clone()))
        .collect();
    // Ties keep a fixed order (the pair's folders, the group's first copy).
    folder_items.sort_by_key(|i| std::cmp::Reverse(i.wasted()));
    file_items.sort_by_key(|i| std::cmp::Reverse(i.wasted()));
    folder_items.extend(file_items);
    folder_items
}
