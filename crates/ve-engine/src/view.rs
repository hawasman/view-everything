//! What the panels show for one Query over one Index generation.

use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use ve_core::category::extension;
use ve_core::{Category, CategoryMap, EntryId, Filter, Index, NameReader, Query, Totals};

/// Extensions listed under each Category in the breakdown.
pub const EXTENSIONS_PER_CATEGORY: usize = 12;

static NEXT_VIEW_ID: AtomicU64 = AtomicU64::new(1);

/// Whether two optional Views are the very same computation.
pub fn same(a: &Option<std::sync::Arc<View>>, b: &Option<std::sync::Arc<View>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

pub struct View {
    /// Unique per computed View; caches of derived drawing data key on it.
    pub id: u64,
    /// The Query text this View was computed for.
    pub query: String,
    pub filter: Filter,
    /// Entries that match the Query themselves, largest On-disk Size first.
    pub flat: Rows,
    /// Filtered Size per Category, largest first.
    pub categories: Vec<CategoryRow>,
    /// Filtered Size over every Indexed Volume.
    pub total: Totals,
    /// What the Treemap draws: the deepest folder that holds everything shown, or the whole
    /// Index when that spans several Locations.
    pub focus: Focus,
    pub took: Duration,
}

/// What the Treemap draws: one folder, or the whole Index with one tile per Location.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Focus {
    /// Every Location side by side: what is shown spans several of them, or the Query is empty.
    Index,
    /// The deepest folder holding everything shown, all of it on one Location.
    Folder(EntryId),
}

/// The root of every Location still in the Index.
fn location_roots(index: &Index) -> impl Iterator<Item = EntryId> + '_ {
    index.volumes().map(|(_, v)| v.root).filter(|&id| index.is_live(id))
}

/// The roots of the Locations `filter` shows something of.
pub fn shown_location_roots<'a>(index: &'a Index, filter: &'a Filter) -> impl Iterator<Item = EntryId> + 'a {
    location_roots(index).filter(|&id| filter.is_shown(id))
}

impl Focus {
    /// The folder drawn; None for the whole Index.
    pub fn folder(self) -> Option<EntryId> {
        match self {
            Focus::Index => None,
            Focus::Folder(id) => Some(id),
        }
    }

    /// What is drawn directly inside: the folder's children, or the root of every Location.
    pub fn children(self, index: &Index) -> std::borrow::Cow<'_, [EntryId]> {
        match self {
            Focus::Index => location_roots(index).collect(),
            Focus::Folder(id) => index.children(id).collect(),
        }
    }

    /// The Filtered Size drawn: the folder's, or that of every Location together.
    pub fn totals(self, index: &Index, filter: &Filter) -> Totals {
        match self {
            Focus::Index => {
                let mut total = Totals::default();
                for root in location_roots(index) {
                    total.add(filter.totals(index, root));
                }
                total
            }
            Focus::Folder(id) => filter.totals(index, id),
        }
    }

    /// What the Treemap and its breadcrumb call it.
    pub fn name(self, index: &Index) -> Cow<'_, str> {
        match self {
            Focus::Index => Cow::Borrowed("Index"),
            Focus::Folder(id) => index.display_name(id),
        }
    }
}

#[derive(Clone)]
pub struct CategoryRow {
    pub category: Category,
    pub totals: Totals,
    /// Largest extensions in this Category.
    pub extensions: Vec<(String, Totals)>,
}

/// Every file of an Index generation, largest On-disk Size first, kept between Queries: a file
/// matched by a Query keeps its size, so a Query's list is this one filtered rather than sorted
/// again. Only folders (whose size is the Query's Filtered Size) are sorted per Query.
#[derive(Default)]
pub struct FileOrder {
    generation: Option<u64>,
    /// File ids, largest On-disk Size first; 4 bytes a file, shared with the empty Query's View.
    /// The sizes are read back from the Index, which is still at `generation` while this order
    /// is used.
    ids: Arc<[EntryId]>,
}

/// A file as it is sorted: its On-disk Size in two halves, so the record is 12 bytes, not 16.
#[derive(Clone, Copy)]
struct Sized {
    size_high: u32,
    size_low: u32,
    id: u32,
}

impl Sized {
    fn new(size: u64, id: EntryId) -> Sized {
        Sized {
            size_high: (size >> 32) as u32,
            size_low: size as u32,
            id: id.0,
        }
    }

    /// Largest first; equal sizes in id order, so the order does not depend on the sort.
    fn key(&self) -> (std::cmp::Reverse<u64>, u32) {
        (
            std::cmp::Reverse((u64::from(self.size_high) << 32) | u64::from(self.size_low)),
            self.id,
        )
    }
}

/// Entries looked at between two checks for cancellation.
const COLLECT_CHUNK: usize = 1 << 18;

impl FileOrder {
    /// Sorts the files of `index` unless this is already their generation. `false` when
    /// `cancelled` stopped it; the order is then unchanged.
    pub fn ensure(&mut self, index: &Index, cancelled: &(dyn Fn() -> bool + Sync)) -> bool {
        if self.generation == Some(index.generation()) {
            return true;
        }
        let generation = index.generation();
        match Self::collect(index, cancelled) {
            Some(files) => self.install(generation, files, cancelled),
            None => false,
        }
    }

    /// Like [`FileOrder::ensure`], but holds the read lock only while the files are collected, not
    /// while they are sorted, so writers and Queries are not kept waiting for the sort.
    pub fn ensure_shared(&mut self, index: &ve_scan::SharedIndex, cancelled: &(dyn Fn() -> bool + Sync)) -> bool {
        let (generation, files) = {
            let index = index.read();
            if self.generation == Some(index.generation()) {
                return true;
            }
            let Some(files) = Self::collect(&index, cancelled) else {
                return false;
            };
            (index.generation(), files)
        };
        self.install(generation, files, cancelled)
    }

    fn is_file(index: &Index, id: EntryId) -> bool {
        index.is_live(id) && !index.is_dir(id) && index.parent(id).is_some()
    }

    /// Every file with its size, in a vector of exactly their number: counted first, so the
    /// vector never grows by doubling.
    fn collect(index: &Index, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<Vec<Sized>> {
        let capacity = index.capacity();
        let mut count = 0;
        for from in (0..capacity).step_by(COLLECT_CHUNK) {
            if cancelled() {
                return None;
            }
            count += (from..(from + COLLECT_CHUNK).min(capacity))
                .into_par_iter()
                .filter(|&i| Self::is_file(index, EntryId(i as u32)))
                .count();
        }
        let mut files = Vec::with_capacity(count);
        for from in (0..capacity).step_by(COLLECT_CHUNK) {
            if cancelled() {
                return None;
            }
            let chunk: Vec<Sized> = (from..(from + COLLECT_CHUNK).min(capacity))
                .into_par_iter()
                .map(|i| EntryId(i as u32))
                .filter(|&id| Self::is_file(index, id))
                .map(|id| Sized::new(index.on_disk(id), id))
                .collect();
            files.extend(chunk);
        }
        Some(files)
    }

    fn install(&mut self, generation: u64, mut files: Vec<Sized>, cancelled: &(dyn Fn() -> bool + Sync)) -> bool {
        // Unstable needs no merge buffer; the key makes the order the same as a stable sort's.
        files.par_sort_unstable_by_key(Sized::key);
        if cancelled() {
            return false;
        }
        self.ids = files.iter().map(|f| EntryId(f.id)).collect();
        self.generation = Some(generation);
        true
    }
}

/// The rows of a View's flat list, largest On-disk Size first.
#[derive(Clone)]
pub struct Rows(RowsRepr);

#[derive(Clone)]
enum RowsRepr {
    /// Every row, for a Query that leaves files out.
    Listed(Vec<EntryId>),
    /// The empty Query's rows: every file, read from [`FileOrder`] rather than copied, with the
    /// folders among them. `folders` holds each folder's row, ascending.
    Merged {
        files: Arc<[EntryId]>,
        folders: Vec<(usize, EntryId)>,
    },
}

impl Rows {
    pub fn len(&self) -> usize {
        match &self.0 {
            RowsRepr::Listed(rows) => rows.len(),
            RowsRepr::Merged { files, folders } => files.len() + folders.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, row: usize) -> Option<&EntryId> {
        match &self.0 {
            RowsRepr::Listed(rows) => rows.get(row),
            RowsRepr::Merged { files, folders } => match folders.binary_search_by_key(&row, |&(at, _)| at) {
                Ok(n) => Some(&folders[n].1),
                // `before` folders come first, so this row is file `row - before`.
                Err(before) => files.get(row - before),
            },
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &EntryId> + '_ {
        let (listed, merged) = match &self.0 {
            RowsRepr::Listed(rows) => (Some(rows.iter()), None),
            RowsRepr::Merged { files, folders } => {
                let mut folders = folders.iter().peekable();
                let mut files = files.iter();
                let rows = (0..self.len()).map(move |row| match folders.next_if(|&&(at, _)| at == row) {
                    Some((_, folder)) => folder,
                    None => files.next().expect("a file for every row a folder does not take"),
                });
                (None, Some(rows))
            }
        };
        listed.into_iter().flatten().chain(merged.into_iter().flatten())
    }

    pub fn contains(&self, id: &EntryId) -> bool {
        self.iter().any(|row| row == id)
    }

    pub fn to_vec(&self) -> Vec<EntryId> {
        self.iter().copied().collect()
    }
}

impl<'a> IntoIterator for &'a Rows {
    type Item = &'a EntryId;
    type IntoIter = Box<dyn Iterator<Item = &'a EntryId> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

impl PartialEq<Vec<EntryId>> for Rows {
    fn eq(&self, other: &Vec<EntryId>) -> bool {
        self.len() == other.len() && self.iter().eq(other)
    }
}

impl std::fmt::Debug for Rows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl View {
    /// The View of `query` over `index`, computed in full.
    pub fn compute(index: &Index, query_text: &str, query: Option<&Query>, categories: &CategoryMap, order: &mut FileOrder) -> View {
        Self::compute_until(index, query_text, query, categories, order, &|| false).expect("never cancelled")
    }

    /// Like [`View::compute`], but gives up with `None` once `cancelled` says so (checked between
    /// phases and inside the Filter), so a Query typed over costs no more time.
    pub fn compute_until(
        index: &Index,
        query_text: &str,
        query: Option<&Query>,
        categories: &CategoryMap,
        order: &mut FileOrder,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<View> {
        let started = Instant::now();
        let filter = Filter::compute_until(index, query, cancelled)?;
        if !order.ensure(index, cancelled) {
            return None;
        }
        if cancelled() {
            return None;
        }

        let mut dirs: Vec<(u64, u32)> = (0..index.capacity())
            .into_par_iter()
            .map(|i| EntryId(i as u32))
            .filter(|&id| filter.is_matched(id) && index.is_live(id) && index.is_dir(id) && index.parent(id).is_some())
            .map(|id| (filter.totals(index, id).on_disk, id.0))
            .collect();
        dirs.par_sort_by_key(|&(size, _)| std::cmp::Reverse(size));
        // Where each folder slots into the file order: after the files of equal size.
        let files = &order.ids;
        let slots: Vec<(usize, EntryId)> = dirs
            .iter()
            .map(|&(size, dir)| (files.partition_point(|&id| index.on_disk(id) >= size), EntryId(dir)))
            .collect();
        let flat = if query.is_none() {
            // The empty Query matches every file: its rows are the file order itself, and the
            // `n`th folder takes the row after its slot and the `n` folders before it.
            let folders = slots.iter().enumerate().map(|(n, &(at, dir))| (at + n, dir)).collect();
            Rows(RowsRepr::Merged {
                files: Arc::clone(files),
                folders,
            })
        } else {
            Rows(RowsRepr::Listed(matched_rows(files, &slots, &filter)))
        };
        if cancelled() {
            return None;
        }
        let total = Focus::Index.totals(index, &filter);

        Some(View {
            id: NEXT_VIEW_ID.fetch_add(1, Ordering::Relaxed),
            query: query_text.to_owned(),
            categories: breakdown(index, &filter, categories),
            focus: focus(index, &filter),
            filter,
            flat,
            total,
            took: started.elapsed(),
        })
    }
}

/// The files of `files` that `filter` matches, with the folders of `slots` before the file at
/// their slot (or after the last file).
fn matched_rows(files: &[EntryId], slots: &[(usize, EntryId)], filter: &Filter) -> Vec<EntryId> {
    // Each worker turns one stretch of the file order into the matching files and the folders
    // that fall in it; the stretches join in order.
    const STRETCH: usize = 1 << 16;
    let stretches = files.len().div_ceil(STRETCH).max(1);
    let parts: Vec<Vec<EntryId>> = (0..stretches)
        .into_par_iter()
        .map(|n| {
            let (from, to) = (n * STRETCH, ((n + 1) * STRETCH).min(files.len()));
            let last = n + 1 == stretches;
            let mut next = slots.partition_point(|&(at, _)| at < from);
            let mut out = Vec::with_capacity(to - from);
            for (at, &id) in (from..to).zip(&files[from..to]) {
                while next < slots.len() && slots[next].0 == at {
                    out.push(slots[next].1);
                    next += 1;
                }
                if filter.is_matched(id) {
                    out.push(id);
                }
            }
            if last {
                out.extend(slots[next..].iter().map(|&(_, dir)| dir));
            }
            out
        })
        .collect();
    let mut flat = Vec::with_capacity(parts.iter().map(Vec::len).sum());
    for part in parts {
        flat.extend(part);
    }
    flat
}

/// See [`View::focus`]. With shown Entries on one Location only, the focus is [`descend`] from
/// its root.
fn focus(index: &Index, filter: &Filter) -> Focus {
    let mut shown = shown_location_roots(index, filter);
    match (shown.next(), shown.next()) {
        (Some(root), None) => Focus::Folder(descend(index, filter, root)),
        _ => Focus::Index,
    }
}

/// The deepest folder under `folder` that holds everything it shows: the descent goes through
/// folders shown only for what they contain and stops above one the Query matches itself, so a
/// zoomed-in Query (`"/home/me/*"`, which matches what is inside the folder) lands on that folder.
pub fn descend(index: &Index, filter: &Filter, mut folder: EntryId) -> EntryId {
    loop {
        let mut shown = index.children(folder).filter(|&c| index.is_live(c) && filter.is_shown(c));
        match (shown.next(), shown.next()) {
            (Some(only), None) if index.is_dir(only) && !filter.is_matched(only) => folder = only,
            _ => return folder,
        }
    }
}

/// Filtered Size per Category and extension, counting each hard-linked file once.
fn breakdown(index: &Index, filter: &Filter, categories: &CategoryMap) -> Vec<CategoryRow> {
    // Each worker folds its slice of the Index into a private map by lower-cased extension; the
    // maps merge afterwards.
    let by_extension = (0..index.capacity())
        .into_par_iter()
        .fold(
            || (HashMap::<String, Totals>::new(), NameReader::default()),
            |(mut by_extension, mut names): (HashMap<String, Totals>, NameReader), i| {
                let id = EntryId(i as u32);
                if !index.is_live(id) || index.is_dir(id) || !filter.is_counted(id) || filter.is_repeated_link(id) {
                    return (by_extension, names);
                }
                let ext = extension(index.name_in(id, &mut names)).unwrap_or("");
                let totals = Totals {
                    logical: index.logical(id),
                    on_disk: index.on_disk(id),
                    files: 1,
                };
                match by_extension.get_mut(ext) {
                    Some(sum) => sum.add(totals),
                    None => by_extension.entry(ext.to_ascii_lowercase()).or_default().add(totals),
                }
                (by_extension, names)
            },
        )
        .map(|(by_extension, _)| by_extension)
        .reduce(HashMap::new, |mut a, b| {
            for (ext, totals) in b {
                a.entry(ext).or_default().add(totals);
            }
            a
        });

    let mut rows: HashMap<Category, CategoryRow> = HashMap::new();
    for (ext, totals) in by_extension {
        let category = categories.of_extension(&ext);
        let row = rows.entry(category).or_insert_with(|| CategoryRow {
            category,
            totals: Totals::default(),
            extensions: Vec::new(),
        });
        row.totals.add(totals);
        let label = if ext.is_empty() { "(none)".to_owned() } else { ext };
        row.extensions.push((label, totals));
    }
    let mut rows: Vec<CategoryRow> = rows.into_values().collect();
    for row in &mut rows {
        row.extensions.sort_unstable_by_key(|(_, t)| std::cmp::Reverse(t.on_disk));
        row.extensions.truncate(EXTENSIONS_PER_CATEGORY);
    }
    rows.sort_unstable_by_key(|r| std::cmp::Reverse(r.totals.on_disk));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use ve_core::{EntryMeta, SyncState};

    #[::core::prelude::v1::test]
    fn the_flat_list_is_largest_first_with_folders_among_the_files() {
        let mut index = Index::new();
        let dir = EntryMeta {
            is_dir: true,
            ..Default::default()
        };
        let file = |size: u64| EntryMeta {
            logical: size,
            on_disk: size,
            ..Default::default()
        };
        let volume = index.add_volume(Path::new("/v"), "ext4", "v", dir, SyncState::Walk);
        let root = index.volume(volume).unwrap().root;
        let small = index.insert(root, "a.rs", file(10));
        let folder = index.insert(root, "d", dir);
        let mid = index.insert(folder, "b.rs", file(50));
        let big = index.insert(root, "c.rs", file(100));
        let tie = index.insert(root, "e.rs", file(10));
        let categories = CategoryMap::builtin();
        let mut order = FileOrder::default();
        let view = View::compute(&index, "", None, &categories, &mut order);
        // `d` holds 50 bytes, as much as `b.rs`; a folder follows the files of its size.
        assert_eq!(view.flat, vec![big, mid, folder, small, tie]);
        // The same order serves a Query: only matches, sizes unchanged.
        let ctx = ve_core::QueryContext::new(categories.clone(), chrono::Local::now());
        let query = Query::parse("ext:rs !b", &ctx).unwrap();
        let view = View::compute(&index, "ext:rs !b", Some(&query), &categories, &mut order);
        assert_eq!(view.flat, vec![big, small, tie]);
    }

    #[::core::prelude::v1::test]
    fn matches_on_several_locations_draw_the_whole_index() {
        let mut index = Index::new();
        let dir = EntryMeta {
            is_dir: true,
            ..Default::default()
        };
        let file = EntryMeta {
            logical: 10,
            on_disk: 10,
            ..Default::default()
        };
        let ssd = index.add_volume(Path::new("/mnt/ssd"), "ext4", "ssd", dir, SyncState::Walk);
        let home = index.add_volume(Path::new("/home"), "ext4", "home", dir, SyncState::Walk);
        let (ssd, home) = (index.volume(ssd).unwrap().root, index.volume(home).unwrap().root);
        let games = index.insert(ssd, "games", dir);
        let poe2 = index.insert(games, "Path of Exile 2", dir);
        index.insert(poe2, "game.bin", file);
        index.insert(games, "other.bin", file);
        let poe1 = index.insert(home, "Path of Exile", dir);
        index.insert(poe1, "game.bin", file);
        let categories = CategoryMap::builtin();
        let ctx = ve_core::QueryContext::new(categories.clone(), chrono::Local::now());
        let focus = |text: &str| {
            let query = Query::parse(text, &ctx).unwrap();
            View::compute(&index, text, Some(&query), &categories, &mut FileOrder::default()).focus
        };
        // Path of Exile is on both Volumes: neither Volume holds everything shown.
        assert_eq!(focus("path of exile"), Focus::Index);
        // An empty Query shows both Volumes.
        assert_eq!(
            View::compute(&index, "", None, &categories, &mut FileOrder::default()).focus,
            Focus::Index
        );
        // Matches on one Volume only: the deepest folder holding them, as before.
        assert_eq!(focus("other"), Focus::Folder(games));
    }
}

#[cfg(test)]
mod order_tests {
    use super::*;
    use std::path::Path;
    use ve_core::{EntryMeta, SyncState};

    fn big_index(files: usize) -> (Index, EntryId) {
        let mut index = Index::new();
        let dir = EntryMeta {
            is_dir: true,
            ..Default::default()
        };
        let volume = index.add_volume(Path::new("/v"), "ext4", "v", dir, SyncState::Walk);
        let root = index.volume(volume).unwrap().root;
        for i in 0..files {
            let size = (i % 1000) as u64 + 1;
            index.insert(
                root,
                &format!("f{i}.rs"),
                EntryMeta {
                    logical: size,
                    on_disk: size,
                    ..Default::default()
                },
            );
        }
        (index, root)
    }

    #[::core::prelude::v1::test]
    fn a_cancelled_compute_gives_nothing_and_leaves_the_order_unset() {
        let (index, _) = big_index(10);
        let mut order = FileOrder::default();
        let categories = CategoryMap::builtin();
        assert!(View::compute_until(&index, "", None, &categories, &mut order, &|| true).is_none());
        assert!(order.generation.is_none());
        assert!(!order.ensure(&index, &|| true));
        assert!(order.ensure(&index, &|| false));
        assert_eq!(order.ids.len(), 10);
    }

    #[::core::prelude::v1::test]
    fn the_list_is_sorted_across_stretch_boundaries() {
        // More files than one stretch (65,536) so the parallel merge joins several.
        let (index, root) = big_index(140_000);
        let mut order = FileOrder::default();
        let view = View::compute(&index, "", None, &CategoryMap::builtin(), &mut order);
        // 140,000 files plus the root folder, which is not listed: with no Query, every Entry.
        assert_eq!(view.flat.len(), 140_000);
        assert_eq!(view.flat.len(), index.entry_count());
        assert!(view.flat.iter().all(|&id| id != root));
        let sizes: Vec<u64> = view.flat.iter().map(|&id| index.on_disk(id)).collect();
        assert!(sizes.windows(2).all(|w| w[0] >= w[1]));
        // Files of equal size are listed in id order, whatever the sort did.
        let rows = view.flat.to_vec();
        assert!(rows.windows(2).all(|w| index.on_disk(w[0]) > index.on_disk(w[1]) || w[0] < w[1]));
        // Rebuilt from the shared lock: same generation, nothing to do.
        let shared = ve_scan::SharedIndex::new(index);
        let mut fresh = FileOrder::default();
        assert!(fresh.ensure_shared(&shared, &|| false));
        assert_eq!(fresh.ids.len(), 140_000);
    }

    #[::core::prelude::v1::test]
    fn the_empty_query_gives_each_row_by_number_as_in_the_list() {
        let (mut index, root) = big_index(140_000);
        let dir = EntryMeta {
            is_dir: true,
            ..Default::default()
        };
        // Folders of one file each, many as large as some of the other files.
        for i in 0..300u64 {
            let folder = index.insert(root, &format!("d{i}"), dir);
            let size = i * 7 + 1;
            let file = EntryMeta {
                logical: size,
                on_disk: size,
                ..Default::default()
            };
            index.insert(folder, &format!("in{i}.rs"), file);
        }
        let size = |id: EntryId| {
            if index.is_dir(id) {
                index.children(id).map(|c| index.on_disk(c)).sum()
            } else {
                index.on_disk(id)
            }
        };
        // Largest first; a folder after the files of its size; otherwise in id order.
        let mut expected: Vec<EntryId> = (0..index.capacity() as u32).map(EntryId).filter(|&id| id != root).collect();
        expected.sort_by_key(|&id| (std::cmp::Reverse(size(id)), index.is_dir(id), id));

        let view = View::compute(&index, "", None, &CategoryMap::builtin(), &mut FileOrder::default());
        assert_eq!(view.flat, expected);
        let by_row: Vec<EntryId> = (0..view.flat.len()).map(|row| *view.flat.get(row).unwrap()).collect();
        assert_eq!(by_row, expected);
        assert!(view.flat.get(expected.len()).is_none());
    }
}
