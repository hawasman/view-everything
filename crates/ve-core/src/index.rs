use crate::column::{Rank, Seq, SparseColumn, U64Column};
use crate::owner::{Owner, OwnerId};
use crate::remote::{AzureRemote, FtpRemote, Remote, S3Remote, SshRemote, WebdavRemote};
use hashbrown::HashTable;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Source of Index generations, shared by every Index in the process.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Identifies one Entry within an [`Index`]. Stable for the lifetime of the in-memory Index;
/// ids are reassigned when an Index is saved and loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntryId(pub u32);

impl EntryId {
    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct VolumeId(pub u32);

/// Everything the Index records about an Entry apart from its name and place in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct EntryMeta {
    pub is_dir: bool,
    /// Logical Size in bytes.
    pub logical: u64,
    /// On-disk Size in bytes.
    pub on_disk: u64,
    /// Modification time in nanoseconds since the Unix epoch.
    pub modified: i64,
    /// Creation time in nanoseconds since the Unix epoch; 0 when the platform or Remote does not report it.
    pub created: i64,
    /// Filesystem identity of the underlying file: the inode on Unix, the MFT record number on
    /// NTFS. Entries sharing a key on one Volume are hard links to one file.
    pub key: u64,
    /// More than one name refers to the underlying file.
    pub hardlinked: bool,
}

/// Refresh interval meaning Manual: too long to ever come due.
pub const MANUAL_REFRESH: Duration = Duration::from_secs(u32::MAX as u64);

/// How a Volume's Index is kept current.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncState {
    /// Re-walk the folder tree and apply differences.
    Walk,
    /// A Remote: re-run `find` over ssh and apply differences.
    Ssh(SshRemote),
    /// Read the NTFS change journal from `next_usn`.
    Ntfs { journal_id: u64, next_usn: i64 },
    /// A Remote: list the bucket again and apply differences. Last, to keep older Indexes readable.
    S3(S3Remote),
    /// A Remote: list the FTP server's folders again and apply differences. Last, as above.
    Ftp(FtpRemote),
    /// A Remote: walk the WebDAV folders again and apply differences. Last, as above.
    Webdav(WebdavRemote),
    /// A Remote: list the container again and apply differences. Last, as above.
    Azure(AzureRemote),
}

/// A Volume's total and free bytes, as measured at a sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capacity {
    pub total: u64,
    pub free: u64,
}

/// An Indexed Volume.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Volume {
    /// Where the filesystem is mounted now, or was when last seen if it is offline.
    pub mount: PathBuf,
    /// What makes this Volume the same Volume at any mount path: the filesystem's UUID or
    /// serial, or device and mount path where the platform has none.
    pub identity: String,
    /// Mounted right now. Not saved: a loaded Volume is offline until the launch finds it.
    #[serde(skip)]
    pub online: bool,
    pub fs_type: String,
    pub root: EntryId,
    pub sync: SyncState,
    /// Last Synced: wall-clock seconds since the Unix epoch, `None` until the first sync completes.
    pub last_synced: Option<i64>,
    /// Capacity measured at that sync.
    pub capacity: Option<Capacity>,
    /// The name the user gave this Remote. Not saved (the settings keep it, the Engine sets it).
    #[serde(skip)]
    pub name: Option<String>,
}

impl Volume {
    /// The Remote this Location is, if it is one.
    pub fn remote(&self) -> Option<Remote> {
        self.sync.remote()
    }

    /// What to show for this Location when it is a Remote: its name, else its address.
    pub fn remote_display_name(&self) -> Option<String> {
        self.remote().map(|r| r.display_name(self.name.as_deref()))
    }

    /// A read-only Remote rather than a mounted Volume.
    pub fn is_remote(&self) -> bool {
        !matches!(self.sync, SyncState::Walk | SyncState::Ntfs { .. })
    }

    /// Whether Catch-up should run at `now` (seconds since the Unix epoch): the Last Synced is
    /// older than `interval`, missing, or in the future (the clock moved back). NTFS Volumes
    /// always catch up because reading the change journal is cheap (ADR-0003). A Remote with a
    /// Manual interval never does.
    pub fn needs_catch_up(&self, now: i64, interval: Duration) -> bool {
        if matches!(self.sync, SyncState::Ntfs { .. }) {
            return true;
        }
        if self.is_remote() && interval >= MANUAL_REFRESH {
            return false;
        }
        match self.last_synced {
            Some(at) => at > now || now - at >= i64::try_from(interval.as_secs()).unwrap_or(i64::MAX),
            None => true,
        }
    }
}

const DIR: u8 = 1;
const HARDLINK: u8 = 2;
const REMOVED: u8 = 4;
const NO_PARENT: u32 = u32::MAX;
const NO_SLOT: u32 = u32::MAX;
/// Allocation unit assumed for On-disk Size: a file's Logical Size rounded up to this is the
/// predicted value, and only files that differ are stored.
const BLOCK_SIZE: u64 = 4096;

const MAGIC: &[u8; 8] = b"VEINDEX\0";
/// v2 adds Last Synced and capacity per Volume; v3 adds the Volume's identity; v4 adds Remotes; v5 adds creation time;
/// v6 stores sizes and creation time (in seconds) in 4 bytes per Entry; v7 interns names, keeps
/// modification time in seconds, stores children as id ranges and only the unpredictable
/// On-disk Sizes and creation times; v8 adds Owners (ADR-0014); v9 front-codes names (ADR-0017).
const FORMAT_VERSION: u32 = 9;

/// A time as stored: whole seconds since the Unix epoch, as the bits of an `i64`.
fn secs(nanos: i64) -> u64 {
    nanos.div_euclid(1_000_000_000) as u64
}

/// A stored time back in nanoseconds.
fn nanos(secs: u64) -> i64 {
    (secs as i64).saturating_mul(1_000_000_000)
}

/// What On-disk Size is expected to be, so only the exceptions are stored.
fn predicted_on_disk(is_dir: bool, logical: u64) -> u64 {
    if is_dir {
        0
    } else {
        logical.div_ceil(BLOCK_SIZE).saturating_mul(BLOCK_SIZE)
    }
}

/// Names per front-coded block: a block's first name is stored whole, so reading any name
/// decodes at most this many (ADR-0017).
const NAME_BLOCK: usize = 16;

/// Appends `value` as LEB128: seven bits a byte, low bits first.
fn push_length(out: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Reads a number written by [`push_length`] at `*at`, moving past it.
#[inline]
fn read_length(bytes: &[u8], at: &mut usize) -> Option<usize> {
    let mut value = 0;
    for shift in [0, 7, 14, 21, 28] {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// How much of `name`, the `n`th, is left out of the stored text: nothing for a block's first
/// name, otherwise the prefix it shares with `last`, cut back to a character boundary.
fn shared_len(n: u32, last: &str, name: &str) -> usize {
    if (n as usize).is_multiple_of(NAME_BLOCK) {
        return 0;
    }
    let mut shared = last.bytes().zip(name.bytes()).take_while(|(a, b)| a == b).count();
    while !name.is_char_boundary(shared) {
        shared -= 1;
    }
    shared
}

/// Records the `n`th name, `shared` of whose `len` bytes are left out: its lengths in `lengths`,
/// and where its block starts in `blocks` if it begins one. `text` is the stored text so far.
fn push_lengths(n: u32, shared: usize, len: usize, text: usize, blocks: &mut Vec<(u32, u32)>, lengths: &mut Vec<u8>) {
    if (n as usize).is_multiple_of(NAME_BLOCK) {
        let offset = |at: usize| u32::try_from(at).expect("Index name storage exceeds 4 GiB");
        blocks.push((offset(text), offset(lengths.len())));
    } else {
        push_length(lengths, shared);
    }
    push_length(lengths, len - shared);
}

/// A `Vec<u8>` that serde reads and writes as one run of bytes rather than byte by byte. In a
/// saved Index it is written as a sequence of bytes and a `String` are: a length, then the bytes.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Bytes, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = Bytes;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bytes")
            }
            fn visit_byte_buf<E: serde::de::Error>(self, bytes: Vec<u8>) -> Result<Bytes, E> {
                Ok(Bytes(bytes))
            }
            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<Bytes, E> {
                Ok(Bytes(bytes.to_vec()))
            }
        }
        deserializer.deserialize_byte_buf(Visitor)
    }
}

/// Where a name is in a [`NameStore`]: its number, and where its lengths and text start.
#[derive(Clone, Copy, Default)]
struct NamePos {
    n: u32,
    lengths: usize,
    text: usize,
}

/// Every distinct Entry name once, numbered, front-coded in blocks of [`NAME_BLOCK`] (ADR-0017):
/// a block's first name is stored whole, every other name as the length of the prefix it shares
/// with the name before it plus the rest. The shared prefix ends on a character boundary, so
/// `text` is whole strings one after another.
#[derive(Default, Serialize, Deserialize)]
struct NameStore {
    len: u32,
    /// Where each block starts in `text` and in `lengths`.
    blocks: Vec<(u32, u32)>,
    /// Per name, as LEB128: the length of the shared prefix (not for a block's first name), then
    /// the length of its part of `text`.
    lengths: Bytes,
    /// The stored part of every name, in number order.
    text: String,
    /// The last name, which the next one is front-coded against; read again after a load.
    #[serde(skip)]
    last: Option<String>,
}

impl NameStore {
    fn len(&self) -> usize {
        self.len as usize
    }

    /// The first name of the block holding name `n`.
    fn block_start(&self, n: u32) -> Option<NamePos> {
        let block = n as usize / NAME_BLOCK;
        let &(text, lengths) = self.blocks.get(block)?;
        Some(NamePos {
            n: (block * NAME_BLOCK) as u32,
            lengths: lengths as usize,
            text: text as usize,
        })
    }

    /// Decodes the name at `at` over the name before it, which `out` holds from `base` on, and
    /// moves `at` to the next name. `None` if the store is damaged there.
    #[inline]
    fn step(&self, at: &mut NamePos, out: &mut String, base: usize) -> Option<()> {
        let lengths = &self.lengths.0;
        let shared = if (at.n as usize).is_multiple_of(NAME_BLOCK) {
            0
        } else {
            read_length(lengths, &mut at.lengths)?
        };
        let len = read_length(lengths, &mut at.lengths)?;
        let rest = self.text.get(at.text..at.text.checked_add(len)?)?;
        let keep = base.checked_add(shared)?;
        if !out.is_char_boundary(keep) {
            return None;
        }
        out.truncate(keep);
        out.push_str(rest);
        at.text += len;
        at.n += 1;
        Some(())
    }

    /// Decodes name `n` into `out` from `base` on.
    fn decode(&self, n: u32, out: &mut String, base: usize) -> Option<()> {
        let mut at = self.block_start(n)?;
        while at.n <= n {
            self.step(&mut at, out, base)?;
        }
        Some(())
    }

    /// Appends name `n` to `out`. A damaged store appends nothing.
    fn push_to(&self, n: u32, out: &mut String) {
        let base = out.len();
        if self.decode(n, out, base).is_none() {
            out.truncate(base);
        }
    }

    /// Name `n` as stored, if it is stored whole: a block's first name.
    fn whole(&self, n: u32) -> Option<&str> {
        let at = self.block_start(n)?;
        let mut lengths = at.lengths;
        let len = read_length(&self.lengths.0, &mut lengths)?;
        self.text.get(at.text..at.text.checked_add(len)?)
    }

    /// Name `n`: borrowed when it is a block's first name, decoded otherwise.
    fn get(&self, n: u32) -> Cow<'_, str> {
        if (n as usize).is_multiple_of(NAME_BLOCK)
            && let Some(name) = self.whole(n)
        {
            return Cow::Borrowed(name);
        }
        let mut name = String::new();
        self.push_to(n, &mut name);
        Cow::Owned(name)
    }

    /// Calls `f` with every name numbered in `range`, in order, each decoded over the one before.
    fn for_each_in(&self, range: std::ops::Range<u32>, mut f: impl FnMut(u32, &str)) {
        let end = range.end.min(self.len);
        if range.start >= end {
            return;
        }
        let mut name = String::new();
        let Some(mut at) = self.block_start(range.start) else {
            return;
        };
        while at.n < end {
            if (at.n as usize).is_multiple_of(NAME_BLOCK) {
                match self.block_start(at.n) {
                    Some(start) => at = start,
                    None => return,
                }
            }
            let n = at.n;
            if self.step(&mut at, &mut name, 0).is_none() {
                return;
            }
            if n >= range.start {
                f(n, &name);
            }
        }
    }

    /// Adds `name` as the next number.
    fn push(&mut self, name: &str) -> u32 {
        let n = self.len;
        let mut last = self.last.take().unwrap_or_default();
        if last.is_empty() && !(n as usize).is_multiple_of(NAME_BLOCK) {
            // After a load: the name before is read once.
            self.push_to(n - 1, &mut last);
        }
        let shared = shared_len(n, &last, name);
        push_lengths(n, shared, name.len(), self.text.len(), &mut self.blocks, &mut self.lengths.0);
        self.text.push_str(&name[shared..]);
        last.clear();
        last.push_str(name);
        self.last = Some(last);
        self.len = n.checked_add(1).expect("more than 4 billion distinct names");
        n
    }
}

/// Blocks of names a [`NameReader`] keeps decoded.
const READER_SLOTS: usize = 64;

/// Reads the names of many Entries without allocating for each: it keeps the blocks of names it
/// decoded last (ADR-0017), so reading Entries in id order decodes each block about once. Use
/// it with one Index at a time; it starts afresh whenever the Index has changed.
#[derive(Default)]
pub struct NameReader {
    generation: u64,
    slots: Vec<NameSlot>,
    /// The name being decoded.
    name: String,
}

/// One decoded block: its names one after another, and where each ends.
struct NameSlot {
    block: usize,
    text: String,
    ends: [usize; NAME_BLOCK],
}

impl NameReader {
    fn read(&mut self, store: &NameStore, generation: u64, n: u32) -> &str {
        if self.slots.is_empty() {
            self.slots = (0..READER_SLOTS)
                .map(|_| NameSlot {
                    block: usize::MAX,
                    text: String::new(),
                    ends: [0; NAME_BLOCK],
                })
                .collect();
        } else if self.generation != generation {
            self.slots.iter_mut().for_each(|slot| slot.block = usize::MAX);
        }
        self.generation = generation;
        let block = n as usize / NAME_BLOCK;
        let first = block * NAME_BLOCK;
        let slot = &mut self.slots[block % READER_SLOTS];
        if slot.block != block {
            slot.block = block;
            slot.text.clear();
            slot.ends = [0; NAME_BLOCK];
            let end = (first + NAME_BLOCK).min(store.len());
            if let Some(mut at) = store.block_start(first as u32) {
                while (at.n as usize) < end && store.step(&mut at, &mut self.name, 0).is_some() {
                    slot.text.push_str(&self.name);
                    slot.ends[at.n as usize - 1 - first] = slot.text.len();
                }
            }
        }
        let i = n as usize - first;
        let start = if i == 0 { 0 } else { slot.ends[i - 1] };
        slot.text.get(start..slot.ends[i]).unwrap_or("")
    }
}

/// A name's hash as [`Names::lookup`] keeps it (32 bits), widened for the table to read.
fn spread(hash: u32) -> u64 {
    (u64::from(hash) << 32) | u64::from(hash)
}

/// The names of an Index, with what interning a name needs.
///
/// Every name differs from the others in a saved Index. In memory a name inserted since the
/// Index was loaded (or since [`Index::idle`]) may repeat an older one: deduplicating against
/// every name needs a lookup over all of them, which costs more than the few repeated names do.
/// Saving stores each name once again.
#[derive(Default, Serialize, Deserialize)]
struct Names {
    store: NameStore,
    /// The names below this number differ from each other; a later one may repeat one of them.
    #[serde(skip)]
    distinct: u32,
    /// Hash and number by name, over the names from `distinct` on, which differ from each
    /// other. Only inserting needs it: built by the first [`Names::intern`] after a load or an
    /// [`Index::idle`], dropped by `idle`. The hash is kept so that growing the table decodes
    /// no names.
    #[serde(skip)]
    lookup: Option<(RandomState, HashTable<(u32, u32)>)>,
    /// Where a name met in `lookup` is decoded to compare it.
    #[serde(skip)]
    scratch: String,
}

impl Names {
    fn len(&self) -> usize {
        self.store.len()
    }

    /// The number of `name`, adding it if no name from `distinct` on is the same.
    fn intern(&mut self, name: &str) -> u32 {
        let Names {
            store,
            distinct,
            lookup,
            scratch,
        } = self;
        let (state, table) = lookup.get_or_insert_with(|| {
            let state = RandomState::new();
            let mut table = HashTable::with_capacity(store.len() - *distinct as usize);
            store.for_each_in(*distinct..store.len, |n, name| {
                let hash = state.hash_one(name) as u32;
                table.insert_unique(spread(hash), (hash, n), |&(h, _)| spread(h));
            });
            (state, table)
        });
        let hash = state.hash_one(name) as u32;
        let same = |&(h, n): &(u32, u32)| {
            if h != hash {
                return false;
            }
            scratch.clear();
            store.push_to(n, scratch);
            scratch.as_str() == name
        };
        match table.entry(spread(hash), same, |&(h, _)| spread(h)) {
            hashbrown::hash_table::Entry::Occupied(e) => e.get().1,
            hashbrown::hash_table::Entry::Vacant(e) => {
                let n = store.push(name);
                e.insert((hash, n));
                n
            }
        }
    }

    /// Drops the lookup. Built from `distinct` = 0 it covered every name, which then all differ.
    fn drop_lookup(&mut self) {
        if self.lookup.take().is_some() && self.distinct == 0 {
            self.distinct = self.len() as u32;
        }
    }

    /// For each name from `distinct` on, in order, the first number with the same text; names
    /// below `distinct` are their own first. Empty, and no name is hashed, when there is no
    /// later name.
    fn first_numbers(&self) -> Vec<u32> {
        let later = self.distinct..self.len() as u32;
        if later.is_empty() {
            return Vec::new();
        }
        // The later names are few (inserted since a load), so each is decoded where it is used.
        let get = |n: u32| self.store.get(n);
        let state = RandomState::new();
        let hash = |n: u32| state.hash_one(&*get(n));
        // One number per text among the later names: the first of them.
        let mut table: HashTable<u32> = HashTable::with_capacity(later.len());
        let mut first = Vec::with_capacity(later.len());
        for n in later {
            match table.entry(hash(n), |&m| get(m) == get(n), |&m| hash(m)) {
                hashbrown::hash_table::Entry::Occupied(e) => first.push(*e.get()),
                hashbrown::hash_table::Entry::Vacant(e) => {
                    e.insert(n);
                    first.push(n);
                }
            }
        }
        // An earlier name with the same text comes before them all.
        self.store.for_each_in(0..self.distinct, |n, name| {
            if let Some(m) = table.find_mut(state.hash_one(name), |&m| *get(m) == *name) {
                *m = n;
            }
        });
        for f in &mut first {
            *f = *table
                .find(hash(*f), |&m| get(m) == get(*f))
                .expect("every later name is in the table");
        }
        first
    }
}

/// Names as formats 7 and 8 stored them: every distinct name whole, one after another.
#[derive(Serialize, Deserialize)]
struct OldNames {
    /// Where each name starts in `bytes`; one more entry than names.
    starts: Vec<u32>,
    bytes: String,
}

impl From<OldNames> for Names {
    /// Front-codes the names in number order, so every Entry keeps its name number.
    fn from(old: OldNames) -> Names {
        let mut names = Names::default();
        for w in old.starts.windows(2) {
            names.store.push(old.bytes.get(w[0] as usize..w[1] as usize).unwrap_or(""));
        }
        names
    }
}

/// The persistent record of every Entry on every Indexed Volume.
///
/// Stored column-wise to keep per-Entry overhead small. Removed Entries leave tombstones that
/// are dropped when the Index is saved. Entries are numbered depth-first when saved, so after a
/// load a folder's children are one run of consecutive ids; children added since then are
/// kept aside until the next save.
#[derive(Default, Serialize, Deserialize)]
pub struct Index {
    parent: Vec<u32>,
    /// Name number per Entry, into `names`.
    name: Vec<u32>,
    flags: Vec<u8>,
    logical: U64Column,
    /// On-disk Size where it is not [`predicted_on_disk`].
    on_disk: SparseColumn,
    /// See [`secs`].
    modified: U64Column,
    /// Creation time (see [`secs`]) where it differs from `modified`.
    created: SparseColumn,
    key: U64Column,
    /// Which Entries are folders; a folder's slot is its rank here.
    dirs: Rank,
    /// First id and length of each folder's run of children, by folder slot.
    child_first: Vec<u32>,
    child_count: Vec<u32>,
    /// Children outside their folder's run, by folder slot; only live ones.
    #[serde(skip)]
    extra_children: HashMap<u32, Vec<EntryId>>,
    names: Names,
    volumes: Vec<Option<Volume>>,
    live: usize,
    /// Owner number on Owner roots only, into `owners`.
    owner: SparseColumn,
    /// Every Owner referred to by `owner`, plus ones no longer referred to until the next save.
    owners: Vec<Owner>,
    #[serde(skip)]
    generation: u64,
    /// Loaded from a format without Owners: every Location needs detection.
    #[serde(skip)]
    owners_stale: bool,
}

/// The format 8 layout (v0.3.0-rc.1): format 9 with every name stored whole. Its columns move
/// over as they are; the names are front-coded once, keeping their numbers.
#[derive(Serialize, Deserialize)]
struct IndexV8 {
    parent: Vec<u32>,
    name: Vec<u32>,
    flags: Vec<u8>,
    logical: U64Column,
    on_disk: SparseColumn,
    modified: U64Column,
    created: SparseColumn,
    key: U64Column,
    dirs: Rank,
    child_first: Vec<u32>,
    child_count: Vec<u32>,
    names: OldNames,
    volumes: Vec<Option<Volume>>,
    live: usize,
    owner: SparseColumn,
    owners: Vec<Owner>,
}

impl From<IndexV8> for Index {
    fn from(old: IndexV8) -> Index {
        Index {
            parent: old.parent,
            name: old.name,
            flags: old.flags,
            logical: old.logical,
            on_disk: old.on_disk,
            modified: old.modified,
            created: old.created,
            key: old.key,
            dirs: old.dirs,
            child_first: old.child_first,
            child_count: old.child_count,
            extra_children: HashMap::new(),
            names: Names::from(old.names),
            volumes: old.volumes,
            live: old.live,
            owner: old.owner,
            owners: old.owners,
            generation: 0,
            owners_stale: false,
        }
    }
}

/// The format 7 layout: format 8 without Owners.
#[derive(Serialize, Deserialize)]
struct IndexV7 {
    parent: Vec<u32>,
    name: Vec<u32>,
    flags: Vec<u8>,
    logical: U64Column,
    on_disk: SparseColumn,
    modified: U64Column,
    created: SparseColumn,
    key: U64Column,
    dirs: Rank,
    child_first: Vec<u32>,
    child_count: Vec<u32>,
    names: OldNames,
    volumes: Vec<Option<Volume>>,
    live: usize,
}

impl From<IndexV7> for IndexV8 {
    fn from(old: IndexV7) -> IndexV8 {
        let mut owner = SparseColumn::default();
        (0..old.parent.len()).for_each(|_| owner.push(None));
        IndexV8 {
            parent: old.parent,
            name: old.name,
            flags: old.flags,
            logical: old.logical,
            on_disk: old.on_disk,
            modified: old.modified,
            created: old.created,
            key: old.key,
            dirs: old.dirs,
            child_first: old.child_first,
            child_count: old.child_count,
            names: old.names,
            volumes: old.volumes,
            live: old.live,
            owner,
            owners: Vec::new(),
        }
    }
}

/// The format 5 layout, read once and converted.
#[derive(Deserialize)]
struct IndexV5 {
    parent: Vec<u32>,
    name_start: Vec<u32>,
    name_len: Vec<u16>,
    flags: Vec<u8>,
    logical: Vec<u64>,
    on_disk: Vec<u64>,
    modified: Vec<i64>,
    created: Vec<i64>,
    key: Vec<u64>,
    slot: Vec<u32>,
    children: Vec<Vec<EntryId>>,
    names: String,
    volumes: Vec<Option<Volume>>,
    live: usize,
}

/// The format 6 layout, read once and converted.
#[derive(Deserialize)]
struct IndexV6 {
    parent: Vec<u32>,
    name_start: Vec<u32>,
    name_len: Vec<u16>,
    flags: Vec<u8>,
    logical: U64Column,
    on_disk: U64Column,
    modified: Vec<i64>,
    created: U64Column,
    key: Vec<u64>,
    slot: Vec<u32>,
    children: Vec<Vec<EntryId>>,
    names: String,
    volumes: Vec<Option<Volume>>,
    live: usize,
}

impl From<IndexV5> for IndexV6 {
    fn from(old: IndexV5) -> IndexV6 {
        let column = |values: Vec<u64>| {
            let mut c = U64Column::default();
            values.into_iter().for_each(|v| c.push(v));
            c
        };
        IndexV6 {
            logical: column(old.logical),
            on_disk: column(old.on_disk),
            created: column(old.created.into_iter().map(secs).collect()),
            parent: old.parent,
            name_start: old.name_start,
            name_len: old.name_len,
            flags: old.flags,
            modified: old.modified,
            key: old.key,
            slot: old.slot,
            children: old.children,
            names: old.names,
            volumes: old.volumes,
            live: old.live,
        }
    }
}

impl From<IndexV6> for Index {
    /// Rebuilds row by row. A saved Index has no tombstones and numbers Entries depth-first,
    /// so every folder's children form one run; a run that is not consecutive goes aside.
    fn from(old: IndexV6) -> Index {
        let n = old.parent.len();
        let mut index = Index::new();
        for i in 0..n {
            let start = old.name_start[i] as usize;
            let name = &old.names[start..start + old.name_len[i] as usize];
            // Pushed, not inserted: the run of children is set from the saved lists below.
            index.push_raw(
                old.parent[i],
                name,
                old.flags[i] & (DIR | HARDLINK),
                old.logical.get(i),
                old.on_disk.get(i),
                secs(old.modified[i]),
                old.created.get(i),
                old.key[i],
            );
        }
        for (i, &slot) in old.slot.iter().enumerate() {
            if slot == NO_SLOT {
                continue;
            }
            debug_assert_eq!(index.dirs.rank(i), slot as usize);
            let kids = &old.children[slot as usize];
            let consecutive = kids.windows(2).all(|w| w[1].0 == w[0].0 + 1);
            if let (true, Some(first)) = (consecutive, kids.first()) {
                index.child_first[slot as usize] = first.0;
                index.child_count[slot as usize] = kids.len() as u32;
            } else if !kids.is_empty() {
                index.extra_children.insert(slot, kids.clone());
            }
        }
        index.volumes = old.volumes;
        debug_assert_eq!(index.live, old.live, "a saved Index has no tombstones");
        index
    }
}

impl Index {
    pub fn new() -> Self {
        let mut index = Self::default();
        index.touch();
        index
    }

    /// Changes on every change, and differs between Index instances (including one loaded from
    /// disk), so observers can tell that derived data is stale.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn touch(&mut self) {
        self.generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    /// Number of Entry ids ever allocated, including removed ones. Valid ids are below this.
    pub fn capacity(&self) -> usize {
        self.parent.len()
    }

    /// Number of Entries currently in the Index, Location roots included.
    pub fn live_count(&self) -> usize {
        self.live
    }

    /// Number of Entries the user sees: every live Entry but the Location roots, which stand for
    /// the Locations themselves. Browse lists this many with no Query, and a Sync reads this many.
    pub fn entry_count(&self) -> usize {
        self.live - self.volumes().filter(|(_, v)| self.is_live(v.root)).count()
    }

    pub fn add_volume(&mut self, mount: &Path, fs_type: &str, identity: &str, meta: EntryMeta, sync: SyncState) -> VolumeId {
        debug_assert!(meta.is_dir, "a Volume root is a folder");
        let root = self.push(NO_PARENT, &mount.to_string_lossy(), meta);
        let volume = Volume {
            mount: mount.to_path_buf(),
            identity: identity.to_owned(),
            online: true,
            fs_type: fs_type.to_owned(),
            root,
            sync,
            last_synced: None,
            capacity: None,
            name: None,
        };
        let id = VolumeId(self.volumes.len() as u32);
        self.volumes.push(Some(volume));
        id
    }

    /// Sets (or with `None` clears) the name shown for the Remote Location `id`.
    pub fn set_remote_name(&mut self, id: VolumeId, name: Option<&str>) {
        let name = name.map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned);
        let Some(Some(volume)) = self.volumes.get_mut(id.0 as usize) else {
            return;
        };
        if volume.name != name {
            volume.name = name;
            self.touch();
        }
    }

    /// Adds a Remote as a Location with only its root, ready for a sync. It is always online;
    /// its root Entry is named by its identity, so paths read `ssh:user@host:/path/...`,
    /// `s3:host/bucket/prefix/...` or `ftp://user@host:port/path/...`.
    pub fn add_remote(&mut self, remote: &Remote) -> VolumeId {
        let identity = remote.identity();
        let meta = EntryMeta {
            is_dir: true,
            ..EntryMeta::default()
        };
        let (fs_type, sync) = remote.sync_state();
        self.add_volume(Path::new(&identity), fs_type, &identity, meta, sync)
    }

    pub fn remove_volume(&mut self, id: VolumeId) {
        if let Some(volume) = self.volumes.get_mut(id.0 as usize).and_then(Option::take) {
            self.remove(volume.root);
        }
    }

    pub fn volumes(&self) -> impl Iterator<Item = (VolumeId, &Volume)> {
        self.volumes
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.as_ref().map(|v| (VolumeId(i as u32), v)))
    }

    pub fn volume(&self, id: VolumeId) -> Option<&Volume> {
        self.volumes.get(id.0 as usize)?.as_ref()
    }

    /// The Volume with filesystem identity `identity`.
    pub fn volume_with_identity(&self, identity: &str) -> Option<VolumeId> {
        self.volumes().find(|(_, v)| v.identity == identity).map(|(id, _)| id)
    }

    /// Records that `id` is mounted at `mount` (a remount keeps every Entry), or not mounted.
    pub fn set_mount(&mut self, id: VolumeId, mount: Option<&Path>) {
        let Some(Some(volume)) = self.volumes.get_mut(id.0 as usize) else {
            return;
        };
        volume.online = mount.is_some();
        let Some(mount) = mount.filter(|m| *m != volume.mount) else {
            return;
        };
        volume.mount = mount.to_path_buf();
        let root = volume.root;
        self.name[root.index()] = self.names.intern(&mount.to_string_lossy());
        self.touch();
    }

    pub fn set_sync_state(&mut self, id: VolumeId, sync: SyncState) {
        if let Some(Some(volume)) = self.volumes.get_mut(id.0 as usize) {
            volume.sync = sync;
            self.touch();
        }
    }

    /// Records that `id` was brought fully up to date at `at` (seconds since the Unix epoch).
    /// Does not change [`Index::generation`]: no Entry moved, so derived data stays valid.
    pub fn mark_synced(&mut self, id: VolumeId, at: i64, capacity: Option<Capacity>) {
        if let Some(Some(volume)) = self.volumes.get_mut(id.0 as usize) {
            volume.last_synced = Some(at);
            volume.capacity = capacity;
        }
    }

    /// Replaces the capacity recorded for `id`. Like [`Index::mark_synced`], not an Entry change.
    pub fn set_capacity(&mut self, id: VolumeId, capacity: Option<Capacity>) {
        if let Some(Some(volume)) = self.volumes.get_mut(id.0 as usize) {
            volume.capacity = capacity;
        }
    }

    /// The Last Synced of the least recently synced Volume. The outer `None` means there are no
    /// Volumes; the inner `None` means some Volume has never finished a sync.
    pub fn oldest_synced(&self) -> Option<Option<i64>> {
        self.volumes().map(|(_, v)| v.last_synced).min()
    }

    /// The Volume whose root is `root`.
    pub fn volume_with_root(&self, root: EntryId) -> Option<VolumeId> {
        self.volumes().find(|(_, v)| v.root == root).map(|(id, _)| id)
    }

    /// The Volume containing `id`.
    pub fn volume_of(&self, id: EntryId) -> Option<VolumeId> {
        self.volume_with_root(self.root_of(id))
    }

    pub fn root_of(&self, mut id: EntryId) -> EntryId {
        while let Some(parent) = self.parent(id) {
            id = parent;
        }
        id
    }

    /// Adds a new Entry under the folder `parent`.
    pub fn insert(&mut self, parent: EntryId, name: &str, meta: EntryMeta) -> EntryId {
        debug_assert!(self.is_dir(parent) && self.is_live(parent));
        let id = self.push(parent.0, name, meta);
        self.attach(parent, id);
        id
    }

    fn push(&mut self, parent: u32, name: &str, meta: EntryMeta) -> EntryId {
        self.push_raw(
            parent,
            name,
            flags_for(&meta),
            meta.logical,
            meta.on_disk,
            secs(meta.modified),
            secs(meta.created),
            meta.key,
        )
    }

    /// Appends a row with times already in stored form, attached to no folder's children.
    #[allow(clippy::too_many_arguments)]
    fn push_raw(
        &mut self,
        parent: u32,
        name: &str,
        flags: u8,
        logical: u64,
        on_disk: u64,
        modified: u64,
        created: u64,
        key: u64,
    ) -> EntryId {
        let id = EntryId(u32::try_from(self.parent.len()).expect("more than 4 billion Entries"));
        let is_dir = flags & DIR != 0;
        self.parent.push(parent);
        let name = self.names.intern(name);
        self.name.push(name);
        self.flags.push(flags);
        self.logical.push(logical);
        self.on_disk
            .push((on_disk != predicted_on_disk(is_dir, logical)).then_some(on_disk));
        self.modified.push(modified);
        self.created.push((created != modified).then_some(created));
        self.key.push(key);
        self.owner.push(None);
        self.dirs.push(is_dir);
        if is_dir {
            self.child_first.push(0);
            self.child_count.push(0);
        }
        self.live += 1;
        self.touch();
        id
    }

    /// Makes `id` (whose `parent` is already `folder`) one of `folder`'s children: the next id
    /// in the folder's run extends it, an id already inside the run is covered, any other id
    /// goes aside.
    fn attach(&mut self, folder: EntryId, id: EntryId) {
        debug_assert_eq!(self.parent[id.index()], folder.0);
        let slot = self.dirs.rank(folder.index());
        let (first, count) = (self.child_first[slot], self.child_count[slot]);
        if count == 0 {
            self.child_first[slot] = id.0;
            self.child_count[slot] = 1;
        } else if id.0 == first + count {
            self.child_count[slot] = count + 1;
        } else if !(first..first + count).contains(&id.0) {
            self.extra_children.entry(slot as u32).or_default().push(id);
        }
    }

    /// Replaces an Entry's sizes, time and identity. Whether it is a folder cannot change;
    /// remove and re-insert instead.
    pub fn update(&mut self, id: EntryId, meta: EntryMeta) {
        let i = id.index();
        debug_assert_eq!(self.flags[i] & DIR != 0, meta.is_dir);
        let flags = (self.flags[i] & !HARDLINK) | if meta.hardlinked { HARDLINK } else { 0 };
        let (modified, created) = (secs(meta.modified), secs(meta.created));
        if self.flags[i] == flags
            && self.logical.get(i) == meta.logical
            && self.on_disk(id) == meta.on_disk
            && self.modified.get(i) == modified
            && self.created.get(i).unwrap_or(modified) == created
            && self.key.get(i) == meta.key
        {
            return;
        }
        self.flags[i] = flags;
        self.logical.set(i, meta.logical);
        self.on_disk.set(
            i,
            (meta.on_disk != predicted_on_disk(meta.is_dir, meta.logical)).then_some(meta.on_disk),
        );
        self.modified.set(i, modified);
        self.created.set(i, (created != modified).then_some(created));
        self.key.set(i, meta.key);
        self.touch();
    }

    /// Moves an Entry (and everything beneath it) to a new parent folder and name.
    pub fn rename(&mut self, id: EntryId, new_parent: EntryId, new_name: &str) {
        debug_assert!(self.is_dir(new_parent) && self.is_live(new_parent));
        self.detach(id);
        self.parent[id.index()] = new_parent.0;
        self.attach(new_parent, id);
        if self.name(id) != new_name {
            self.name[id.index()] = self.names.intern(new_name);
        }
        self.touch();
    }

    /// Removes an Entry and everything beneath it.
    pub fn remove(&mut self, id: EntryId) {
        if !self.is_live(id) {
            return;
        }
        self.detach(id);
        self.tombstone(id);
        self.touch();
    }

    /// Removes several children of `dir` and everything beneath them, detaching them in one
    /// pass rather than one search per child.
    pub fn remove_children(&mut self, dir: EntryId, ids: &[EntryId]) {
        if ids.is_empty() {
            return;
        }
        let gone: std::collections::HashSet<EntryId> = ids.iter().copied().collect();
        let slot = self.dirs.rank(dir.index()) as u32;
        if let Some(extra) = self.extra_children.get_mut(&slot) {
            extra.retain(|c| !gone.contains(c));
            if extra.is_empty() {
                self.extra_children.remove(&slot);
            }
        }
        for &id in ids {
            if self.is_live(id) {
                self.tombstone(id);
            }
        }
        self.touch();
    }

    /// Marks `id` and everything beneath it removed. The removed Entries stay in their
    /// folders' runs (skipped as removed) and leave the side lists.
    fn tombstone(&mut self, id: EntryId) {
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            let i = current.index();
            self.flags[i] |= REMOVED;
            self.live -= 1;
            if self.dirs.contains(i) {
                stack.extend(self.children(current));
                self.extra_children.remove(&(self.dirs.rank(i) as u32));
            }
        }
    }

    /// Takes `id` out of its folder's side list; an id in the folder's run is skipped once its
    /// parent or removed flag changes.
    fn detach(&mut self, id: EntryId) {
        let parent = self.parent[id.index()];
        if parent == NO_PARENT {
            return;
        }
        let slot = self.dirs.rank(parent as usize);
        let (first, count) = (self.child_first[slot], self.child_count[slot]);
        if (first..first + count).contains(&id.0) {
            return;
        }
        if let Some(extra) = self.extra_children.get_mut(&(slot as u32)) {
            if let Some(pos) = extra.iter().position(|&c| c == id) {
                extra.swap_remove(pos);
            }
            if extra.is_empty() {
                self.extra_children.remove(&(slot as u32));
            }
        }
    }

    /// Frees what only inserting needs, for when no sync is running: the name lookup table
    /// and the spare capacity the columns grew by. Reallocating 200 MB of columns holds the
    /// write lock for a frame or two, so it is done only after real growth (a first scan),
    /// not after a Catch-up that added a few Entries to a loaded Index.
    pub fn idle(&mut self) {
        self.names.drop_lookup();
        let grown = |len: usize, capacity: usize| capacity > len + len / 4;
        if grown(self.parent.len(), self.parent.capacity()) {
            self.shrink_columns();
        }
        if grown(self.names.store.text.len(), self.names.store.text.capacity()) {
            self.shrink_names();
        }
        self.extra_children.shrink_to_fit();
    }

    fn shrink_columns(&mut self) {
        self.parent.shrink_to_fit();
        self.name.shrink_to_fit();
        self.flags.shrink_to_fit();
        self.logical.shrink_to_fit();
        self.on_disk.shrink_to_fit();
        self.modified.shrink_to_fit();
        self.created.shrink_to_fit();
        self.key.shrink_to_fit();
        self.owner.shrink_to_fit();
        self.dirs.shrink_to_fit();
        self.child_first.shrink_to_fit();
        self.child_count.shrink_to_fit();
    }

    fn shrink_names(&mut self) {
        let store = &mut self.names.store;
        store.blocks.shrink_to_fit();
        store.lengths.0.shrink_to_fit();
        store.text.shrink_to_fit();
    }

    #[inline]
    pub fn is_live(&self, id: EntryId) -> bool {
        self.flags.get(id.index()).is_some_and(|f| f & REMOVED == 0)
    }

    #[inline]
    pub fn is_dir(&self, id: EntryId) -> bool {
        self.flags[id.index()] & DIR != 0
    }

    #[inline]
    pub fn is_hardlinked(&self, id: EntryId) -> bool {
        self.flags[id.index()] & HARDLINK != 0
    }

    /// An Entry's name. Names are stored front-coded (ADR-0017), so most are decoded into a new
    /// `String`; to read the names of many Entries, use [`Index::name_in`] or
    /// [`Index::push_name`], which allocate nothing per name.
    #[inline]
    pub fn name(&self, id: EntryId) -> Cow<'_, str> {
        self.names.store.get(self.name[id.index()])
    }

    /// An Entry's name, decoded through `reader`, which keeps what it decoded for the next call.
    #[inline]
    pub fn name_in<'r>(&self, id: EntryId, reader: &'r mut NameReader) -> &'r str {
        reader.read(&self.names.store, self.generation, self.name[id.index()])
    }

    /// Appends an Entry's name to `out`.
    #[inline]
    pub fn push_name(&self, id: EntryId, out: &mut String) {
        self.names.store.push_to(self.name[id.index()], out);
    }

    /// What to show for `id`: its name, except that the root of a Remote Location the user named
    /// shows that name in place of its address. The path of the Entry is unchanged.
    pub fn display_name(&self, id: EntryId) -> Cow<'_, str> {
        if self.parent(id).is_none()
            && let Some(name) = self
                .volume_with_root(id)
                .and_then(|v| self.volume(v))
                .and_then(|v| v.name.as_deref())
        {
            return Cow::Borrowed(name);
        }
        self.name(id)
    }

    #[inline]
    pub fn parent(&self, id: EntryId) -> Option<EntryId> {
        let p = self.parent[id.index()];
        (p != NO_PARENT).then_some(EntryId(p))
    }

    /// Levels below the Location root; the root is 0.
    pub fn depth(&self, id: EntryId) -> u32 {
        std::iter::successors(self.parent(id), |&p| self.parent(p)).count() as u32
    }

    #[inline]
    pub fn logical(&self, id: EntryId) -> u64 {
        self.logical.get(id.index())
    }

    #[inline]
    pub fn on_disk(&self, id: EntryId) -> u64 {
        let i = id.index();
        self.on_disk
            .get(i)
            .unwrap_or_else(|| predicted_on_disk(self.is_dir(id), self.logical.get(i)))
    }

    /// Modification time in ns since the Unix epoch, to the whole second; 0 when unknown.
    #[inline]
    pub fn modified(&self, id: EntryId) -> i64 {
        nanos(self.modified.get(id.index()))
    }

    /// Creation time in ns since the Unix epoch, to the whole second; 0 when unknown.
    #[inline]
    pub fn created(&self, id: EntryId) -> i64 {
        let i = id.index();
        nanos(self.created.get(i).unwrap_or_else(|| self.modified.get(i)))
    }

    #[inline]
    pub fn key(&self, id: EntryId) -> u64 {
        self.key.get(id.index())
    }

    pub fn meta(&self, id: EntryId) -> EntryMeta {
        EntryMeta {
            is_dir: self.is_dir(id),
            logical: self.logical(id),
            on_disk: self.on_disk(id),
            modified: self.modified(id),
            created: self.created(id),
            key: self.key(id),
            hardlinked: self.is_hardlinked(id),
        }
    }

    /// The live children of a folder, in no particular order; none for a file.
    #[inline]
    pub fn children(&self, id: EntryId) -> Children<'_> {
        let i = id.index();
        let (run, extra) = if self.dirs.contains(i) {
            let slot = self.dirs.rank(i);
            let first = self.child_first[slot];
            let extra = self.extra_children.get(&(slot as u32)).map_or(&[][..], Vec::as_slice);
            (first..first + self.child_count[slot], extra)
        } else {
            (0..0, &[][..])
        };
        Children {
            index: self,
            parent: id.0,
            run,
            extra: extra.iter(),
        }
    }

    /// Whether a folder has any live child.
    pub fn has_children(&self, id: EntryId) -> bool {
        self.children(id).next().is_some()
    }

    /// Dense number of a folder, below [`Index::folder_slots`]; `None` for files.
    #[inline]
    pub fn folder_slot(&self, id: EntryId) -> Option<usize> {
        let i = id.index();
        self.dirs.contains(i).then(|| self.dirs.rank(i))
    }

    pub fn folder_slots(&self) -> usize {
        self.dirs.total()
    }

    pub fn child_named(&self, dir: EntryId, name: &str) -> Option<EntryId> {
        let mut child = String::new();
        self.children(dir).find(|&c| {
            child.clear();
            self.push_name(c, &mut child);
            child == name
        })
    }

    /// Replaces the Owners of the Location (or folder) `root`: every Owner root beneath it is
    /// forgotten and `roots` become the Owner roots. Equal Owners share one [`OwnerId`].
    /// Owners nothing refers to any more stay in the table until the next save.
    pub fn set_owners(&mut self, root: EntryId, roots: Vec<(EntryId, Owner)>) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            self.owner.set(id.index(), None);
            if self.dirs.contains(id.index()) {
                stack.extend(self.children(id));
            }
        }
        let mut by_owner: HashMap<&Owner, u32> = self.owners.iter().enumerate().map(|(i, o)| (o, i as u32)).collect();
        let mut added = Vec::new();
        let mut marks = Vec::with_capacity(roots.len());
        for (id, owner) in &roots {
            let n = match by_owner.get(owner) {
                Some(&n) => n,
                None => {
                    let n = (self.owners.len() + added.len()) as u32;
                    added.push(owner.clone());
                    by_owner.insert(owner, n);
                    n
                }
            };
            marks.push((*id, n));
        }
        drop(by_owner);
        self.owners.extend(added);
        for (id, n) in marks {
            // A root found before a concurrent removal is simply not marked.
            if self.is_live(id) {
                self.owner.set(id.index(), Some(u64::from(n)));
            }
        }
        self.owners_stale = false;
        self.touch();
    }

    /// The Owner `id` is the Owner root of, if it is one.
    #[inline]
    pub fn owner_root_at(&self, id: EntryId) -> Option<OwnerId> {
        self.owner.get(id.index()).map(|n| OwnerId(n as u32))
    }

    /// The Owner of an Entry (CONTEXT.md): that of the nearest Owner root at or above it, with
    /// that root.
    pub fn owner_of(&self, id: EntryId) -> Option<(EntryId, OwnerId)> {
        std::iter::successors(Some(id), |&c| self.parent(c)).find_map(|c| self.owner_root_at(c).map(|o| (c, o)))
    }

    pub fn owner(&self, id: OwnerId) -> &Owner {
        &self.owners[id.0 as usize]
    }

    /// The Owner of an Entry, for showing it: [`Index::owner_of`] without the root.
    pub fn entry_owner(&self, id: EntryId) -> Option<&Owner> {
        self.owner_of(id).map(|(_, o)| self.owner(o))
    }

    /// Every live Owner root with its Owner.
    pub fn owner_roots(&self) -> impl Iterator<Item = (EntryId, OwnerId)> + '_ {
        (0..self.capacity())
            .map(|i| EntryId(i as u32))
            .filter(|&id| self.is_live(id))
            .filter_map(|id| self.owner_root_at(id).map(|o| (id, o)))
    }

    /// Whether the Index was loaded from a format without Owners, so every Location needs
    /// detection before Owners mean anything. Cleared by the first [`Index::set_owners`].
    pub fn owners_stale(&self) -> bool {
        self.owners_stale
    }

    /// Full path of an Entry. A Remote's paths are the server's, joined with `/` on every OS.
    pub fn path(&self, id: EntryId) -> PathBuf {
        let mut chain = vec![id];
        let mut current = id;
        while let Some(parent) = self.parent(current) {
            chain.push(parent);
            current = parent;
        }
        let remote = self
            .volume_with_root(current)
            .and_then(|v| self.volume(v))
            .is_some_and(Volume::is_remote);
        if remote {
            let mut path = String::new();
            self.write_match_path(id, &mut path, &mut chain);
            return PathBuf::from(path);
        }
        let mut path = PathBuf::from(&*self.name(current));
        for &component in chain.iter().rev().skip(1) {
            path.push(&*self.name(component));
        }
        path
    }

    /// Writes the full path of an Entry into `out` with `/` separators, for matching.
    /// `chain` is scratch space reused between calls.
    pub fn write_match_path(&self, id: EntryId, out: &mut String, chain: &mut Vec<EntryId>) {
        out.clear();
        chain.clear();
        let mut current = id;
        chain.push(current);
        while let Some(parent) = self.parent(current) {
            chain.push(parent);
            current = parent;
        }
        let (root, rest) = chain.split_last().expect("chain holds at least the Entry");
        self.push_name(*root, out);
        // A Windows root such as `C:\` is written with `/` too.
        while let Some(at) = out.find('\\') {
            out.replace_range(at..at + 1, "/");
        }
        for &component in rest.iter().rev() {
            if !out.ends_with('/') {
                out.push('/');
            }
            self.push_name(component, out);
        }
    }

    /// The Entry at `path`, if indexed.
    pub fn find_path(&self, path: &Path) -> Option<EntryId> {
        let (_, volume) = self
            .volumes()
            .filter(|(_, v)| path.starts_with(&v.mount))
            .max_by_key(|(_, v)| v.mount.as_os_str().len())?;
        let rest = path.strip_prefix(&volume.mount).ok()?;
        let mut current = volume.root;
        for component in rest.components() {
            current = self.child_named(current, component.as_os_str().to_str()?)?;
        }
        Some(current)
    }

    /// A copy containing only live Entries, with ids renumbered in depth-first order: what
    /// [`Index::save`] writes, built in full. Kept to check [`SaveView`] against.
    #[cfg(test)]
    fn compacted(&self) -> Index {
        let mut out = Index::new();
        let mut roots: Vec<(EntryId, Owner)> = Vec::new();
        let carry = |old: EntryId, new: EntryId, roots: &mut Vec<(EntryId, Owner)>| {
            if let Some(o) = self.owner_root_at(old) {
                roots.push((new, self.owner(o).clone()));
            }
        };
        for volume in self.volumes.iter() {
            let Some(volume) = volume else {
                out.volumes.push(None);
                continue;
            };
            let root = out.push(NO_PARENT, &self.name(volume.root), self.meta(volume.root));
            carry(volume.root, root, &mut roots);
            out.volumes.push(Some(Volume { root, ..volume.clone() }));
            let mut stack = vec![(volume.root, root)];
            while let Some((old, new)) = stack.pop() {
                for child in self.children(old) {
                    let copy = out.insert(new, &self.name(child), self.meta(child));
                    carry(child, copy, &mut roots);
                    if self.is_dir(child) {
                        stack.push((child, copy));
                    }
                }
            }
        }
        for (id, owner) in roots {
            let n = match out.owners.iter().position(|o| *o == owner) {
                Some(n) => n,
                None => {
                    out.owners.push(owner);
                    out.owners.len() - 1
                }
            };
            out.owner.set(id.index(), Some(n as u64));
        }
        // Marks went to the column's overlay; a saved column has them in place.
        let rows: Vec<u32> = (0..out.capacity() as u32).collect();
        out.owner = out.owner.reordered(&rows);
        out
    }

    /// The live Entries in the order a compacted copy would number them, and the volumes with
    /// their roots renumbered: everything [`SaveView`] needs, at 4 bytes per Entry and 8 per
    /// folder rather than a second Index.
    fn save_view(&self) -> SaveView<'_> {
        let mut order: Vec<u32> = Vec::with_capacity(self.live);
        // The walk numbers a folder's children one after another when it pops the folder, so a
        // child's new parent and a folder's first child are known per folder, not per Entry.
        let mut folder_id = vec![NO_PARENT; self.folder_slots()];
        let mut first_child = vec![0; self.folder_slots()];
        let mut volumes = Vec::with_capacity(self.volumes.len());
        for volume in self.volumes.iter() {
            let Some(volume) = volume else {
                volumes.push(None);
                continue;
            };
            let root = EntryId(order.len() as u32);
            let mut number = |old: EntryId, order: &mut Vec<u32>| {
                if let Some(slot) = self.folder_slot(old) {
                    folder_id[slot] = order.len() as u32;
                }
                order.push(old.0);
            };
            number(volume.root, &mut order);
            volumes.push(Some(Volume { root, ..volume.clone() }));
            let mut stack = vec![volume.root];
            while let Some(old) = stack.pop() {
                let first = order.len() as u32;
                for child in self.children(old) {
                    number(child, &mut order);
                    if self.is_dir(child) {
                        stack.push(child);
                    }
                }
                if order.len() as u32 > first {
                    first_child[self.dirs.rank(old.index())] = first;
                }
            }
        }
        SaveView {
            index: self,
            order,
            folder_id,
            first_child,
            volumes,
        }
    }

    /// Writes the Index to `path` atomically, readable only by the current user.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let view = self.save_view();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        {
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut out = BufWriter::new(options.open(&tmp)?);
            out.write_all(MAGIC)?;
            out.write_all(&FORMAT_VERSION.to_le_bytes())?;
            bincode::serialize_into(&mut out, &view).map_err(io::Error::other)?;
            out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        }
        fs::rename(&tmp, path)
    }

    /// Reads an Index written by [`Index::save`].
    pub fn load(path: &Path) -> io::Result<Index> {
        let mut input = BufReader::new(fs::File::open(path)?);
        let mut magic = [0u8; 8];
        input.read_exact(&mut magic)?;
        let mut version = [0u8; 4];
        input.read_exact(&mut version)?;
        if &magic != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a saved Index"));
        }
        let version = u32::from_le_bytes(version);
        let mut index: Index = match version {
            FORMAT_VERSION => bincode::deserialize_from(input),
            8 => bincode::deserialize_from::<_, IndexV8>(input).map(Index::from),
            7 => bincode::deserialize_from::<_, IndexV7>(input).map(|v7| Index::from(IndexV8::from(v7))),
            6 => bincode::deserialize_from::<_, IndexV6>(input).map(Index::from),
            5 => bincode::deserialize_from::<_, IndexV5>(input).map(|v5| Index::from(IndexV6::from(v5))),
            // Older layouts are not migrated: the Index is cheap to rebuild by a scan.
            v if v < FORMAT_VERSION => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("saved by an older version (format {v}); needs rebuild"),
                ));
            }
            v => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("saved by a newer version (format {v})"),
                ));
            }
        }
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        index.owners_stale = version < 8;
        // A saved Index stores each name once; read by doubling, the columns hold spare room.
        index.names.lookup = None;
        index.names.distinct = index.names.len() as u32;
        index.shrink_columns();
        index.shrink_names();
        index.touch();
        Ok(index)
    }
}

fn flags_for(meta: &EntryMeta) -> u8 {
    (if meta.is_dir { DIR } else { 0 }) | (if meta.hardlinked { HARDLINK } else { 0 })
}

/// The live children of a folder: see [`Index::children`].
#[derive(Clone)]
pub struct Children<'a> {
    index: &'a Index,
    parent: u32,
    /// The folder's run of ids; those still its live children are yielded.
    run: std::ops::Range<u32>,
    extra: std::slice::Iter<'a, EntryId>,
}

impl Iterator for Children<'_> {
    type Item = EntryId;

    #[inline]
    fn next(&mut self) -> Option<EntryId> {
        let ix = self.index;
        for c in self.run.by_ref() {
            let i = c as usize;
            if ix.parent[i] == self.parent && ix.flags[i] & REMOVED == 0 {
                return Some(EntryId(c));
            }
        }
        self.extra.next().copied()
    }
}

/// The Index as a compacted copy would hold it, serialised field by field from the live
/// Index without the copy (which doubled memory during every save).
struct SaveView<'a> {
    index: &'a Index,
    /// Old ids, in new id order.
    order: Vec<u32>,
    /// The new id of each folder by its slot; `NO_PARENT` for folders not saved.
    folder_id: Vec<u32>,
    /// The new id of each folder's first child by its slot; 0 for none, as a compacted copy has.
    first_child: Vec<u32>,
    volumes: Vec<Option<Volume>>,
}

impl Serialize for SaveView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let (ix, order, n) = (self.index, &self.order, self.order.len());
        let rows = order.iter().map(|&o| o as usize);
        let folders = rows.clone().filter(|&o| ix.dirs.contains(o));
        let parent = rows.clone().map(|o| match ix.parent[o] {
            NO_PARENT => NO_PARENT,
            p => self.folder_id[ix.dirs.rank(p as usize)],
        });

        // Names are numbered in order of first use, as inserting them one by one would; a name
        // repeated since the load is the same name.
        let first = ix.names.first_numbers();
        let distinct = ix.names.distinct;
        let name_of = |o: usize| match ix.name[o] {
            old if old < distinct => old,
            old => first[(old - distinct) as usize],
        };
        let mut new_name = vec![u32::MAX; ix.names.len()];
        let mut name_order: Vec<u32> = Vec::new();
        for o in rows.clone() {
            let old = name_of(o);
            if new_name[old as usize] == u32::MAX {
                new_name[old as usize] = name_order.len() as u32;
                name_order.push(old);
            }
        }
        let name = rows.clone().map(|o| new_name[name_of(o) as usize]);

        let mut dirs = Rank::default();
        rows.clone().for_each(|o| dirs.push(ix.dirs.contains(o)));
        // Children were numbered consecutively, from the first one met.
        let child_first = folders.clone().map(|o| self.first_child[ix.dirs.rank(o)]);
        let child_count = folders.clone().map(|o| ix.children(EntryId(o as u32)).count() as u32);

        // Owners are numbered in order of first use too; unreferenced ones are dropped.
        let mut new_owner = vec![u32::MAX; ix.owners.len()];
        let mut owners: Vec<&Owner> = Vec::new();
        let mut owner = SparseColumn::default();
        for o in rows.clone() {
            owner.push(ix.owner.get(o).map(|old| {
                let old = old as usize;
                if new_owner[old] == u32::MAX {
                    new_owner[old] = owners.len() as u32;
                    owners.push(&ix.owners[old]);
                }
                u64::from(new_owner[old])
            }));
        }

        let mut s = serializer.serialize_struct("Index", 16)?;
        s.serialize_field("parent", &Seq::new(n, parent))?;
        s.serialize_field("name", &Seq::new(n, name))?;
        s.serialize_field("flags", &Seq::new(n, rows.clone().map(|o| ix.flags[o] & (DIR | HARDLINK))))?;
        s.serialize_field("logical", &ix.logical.reordered(order))?;
        s.serialize_field("on_disk", &ix.on_disk.reordered(order))?;
        s.serialize_field("modified", &ix.modified.reordered(order))?;
        s.serialize_field("created", &ix.created.reordered(order))?;
        s.serialize_field("key", &ix.key.reordered(order))?;
        s.serialize_field("dirs", &dirs)?;
        s.serialize_field("child_first", &Seq::new(dirs.total(), child_first))?;
        s.serialize_field("child_count", &Seq::new(dirs.total(), child_count))?;
        s.serialize_field(
            "names",
            &NamesView {
                store: &ix.names.store,
                generation: ix.generation,
                order: &name_order,
            },
        )?;
        s.serialize_field("volumes", &self.volumes)?;
        s.serialize_field("live", &n)?;
        s.serialize_field("owner", &owner)?;
        s.serialize_field("owners", &owners)?;
        s.end()
    }
}

/// Serialises as the [`Names`] of a compacted copy would: the names `order` (old numbers, in
/// new number order), front-coded afresh. Their lengths are coded first, about two bytes a
/// name; their text is decoded again while it is written, so no second copy of it is made.
struct NamesView<'a> {
    store: &'a NameStore,
    generation: u64,
    order: &'a [u32],
}

impl Serialize for NamesView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut reader = NameReader::default();
        let mut last = String::new();
        let (mut blocks, mut lengths, mut text) = (Vec::new(), Vec::new(), 0);
        for (n, &old) in self.order.iter().enumerate() {
            let name = reader.read(self.store, self.generation, old);
            let shared = shared_len(n as u32, &last, name);
            push_lengths(n as u32, shared, name.len(), text, &mut blocks, &mut lengths);
            text += name.len() - shared;
            last.clear();
            last.push_str(name);
        }
        let mut s = serializer.serialize_struct("NameStore", 4)?;
        s.serialize_field("len", &(self.order.len() as u32))?;
        s.serialize_field("blocks", &blocks)?;
        s.serialize_field("lengths", &Bytes(lengths))?;
        s.serialize_field("text", &NameText { view: self, len: text })?;
        s.end()
    }
}

/// The text of a [`NamesView`]: a `String` serialises as its length and bytes, as a sequence of
/// bytes does.
struct NameText<'a> {
    view: &'a NamesView<'a>,
    len: usize,
}

impl Serialize for NameText<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let NamesView { store, generation, order } = *self.view;
        let mut seq = serializer.serialize_seq(Some(self.len))?;
        let mut reader = NameReader::default();
        let mut last = String::new();
        for (n, &old) in order.iter().enumerate() {
            let name = reader.read(store, generation, old);
            for byte in name[shared_len(n as u32, &last, name)..].bytes() {
                seq.serialize_element(&byte)?;
            }
            last.clear();
            last.push_str(name);
        }
        seq.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::OwnerKind;

    fn meta(is_dir: bool, size: u64) -> EntryMeta {
        EntryMeta {
            is_dir,
            logical: size,
            on_disk: size,
            modified: 1_700_000_000_123_456_789,
            created: -5_500_000_000,
            key: size,
            hardlinked: false,
        }
    }

    /// An Index with removed Entries, a rename, a moved folder and wide values, so ids, slots
    /// and names all need renumbering when saved.
    fn churned() -> Index {
        let mut index = Index::new();
        let v = index.add_volume(Path::new("/v"), "ext4", "uuid", meta(true, 0), SyncState::Walk);
        let root = index.volume(v).unwrap().root;
        let a = index.insert(root, "a", meta(true, 1));
        let b = index.insert(root, "b", meta(true, 2));
        let gone = index.insert(a, "gone", meta(true, 3));
        index.insert(gone, "deep", meta(false, 4));
        index.insert(a, "big", meta(false, 5 << 32));
        let c = index.insert(b, "c", meta(true, 6));
        index.insert(c, "file", meta(false, u64::MAX));
        // An Owner root that is then removed: its Owner is kept in the table but not saved.
        index.set_owners(root, vec![(gone, owner(OwnerKind::Project, "gone"))]);
        index.remove(gone);
        index.rename(c, a, "renamed");
        index.add_volume(Path::new("/w"), "ext4", "uuid2", meta(true, 0), SyncState::Walk);
        // Two roots sharing one Owner; the detection replaces the Location's earlier roots.
        index.set_owners(
            root,
            vec![
                (a, owner(OwnerKind::Game, "Same")),
                (b, owner(OwnerKind::Game, "Same")),
                (c, owner(OwnerKind::Project, "c")),
            ],
        );
        index
    }

    #[test]
    fn the_streamed_save_is_byte_for_byte_the_compacted_copy() {
        let index = churned();
        assert_eq!(
            bincode::serialize(&index.save_view()).unwrap(),
            bincode::serialize(&index.compacted()).unwrap()
        );
    }

    /// The columns formats 5 and 6 share, taken from `index` through its accessors.
    struct OldColumns {
        parent: Vec<u32>,
        name_start: Vec<u32>,
        name_len: Vec<u16>,
        flags: Vec<u8>,
        slot: Vec<u32>,
        children: Vec<Vec<EntryId>>,
        names: String,
    }

    fn old_columns(index: &Index) -> OldColumns {
        let mut old = OldColumns {
            parent: Vec::new(),
            name_start: Vec::new(),
            name_len: Vec::new(),
            flags: Vec::new(),
            slot: Vec::new(),
            children: Vec::new(),
            names: String::new(),
        };
        for i in 0..index.capacity() {
            let id = EntryId(i as u32);
            old.parent.push(index.parent(id).map_or(NO_PARENT, |p| p.0));
            old.name_start.push(old.names.len() as u32);
            old.name_len.push(index.name(id).len() as u16);
            old.names.push_str(&index.name(id));
            old.flags.push(index.flags[i]);
            match index.folder_slot(id) {
                Some(slot) => {
                    old.slot.push(slot as u32);
                    old.children.push(index.children(id).collect());
                }
                None => old.slot.push(NO_SLOT),
            }
        }
        old
    }

    fn load_bytes(version: u32, body: Vec<u8>) -> Index {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        let mut bytes = MAGIC.to_vec();
        bytes.extend(version.to_le_bytes());
        bytes.extend(body);
        fs::write(&path, bytes).unwrap();
        Index::load(&path).unwrap()
    }

    /// `index` with every Owner forgotten, as a format before 8 would hold it.
    fn unowned(mut index: Index) -> Index {
        let roots: Vec<EntryId> = index.volumes().map(|(_, v)| v.root).collect();
        for root in roots {
            index.set_owners(root, Vec::new());
        }
        index
    }

    #[test]
    fn a_format_5_index_loads_with_every_value() {
        let index = unowned(churned()).compacted();
        let old = old_columns(&index);
        let ids = (0..index.capacity()).map(|i| EntryId(i as u32));
        // Format 5 kept full u64 sizes and i64 nanosecond times.
        #[derive(Serialize)]
        struct V5<'a> {
            parent: &'a [u32],
            name_start: &'a [u32],
            name_len: &'a [u16],
            flags: &'a [u8],
            logical: Vec<u64>,
            on_disk: Vec<u64>,
            modified: Vec<i64>,
            created: Vec<i64>,
            key: Vec<u64>,
            slot: &'a [u32],
            children: &'a [Vec<EntryId>],
            names: &'a str,
            volumes: &'a [Option<Volume>],
            live: usize,
        }
        let v5 = V5 {
            parent: &old.parent,
            name_start: &old.name_start,
            name_len: &old.name_len,
            flags: &old.flags,
            logical: ids.clone().map(|id| index.logical(id)).collect(),
            on_disk: ids.clone().map(|id| index.on_disk(id)).collect(),
            modified: ids.clone().map(|id| index.modified(id) + 123_456_789).collect(),
            created: ids.clone().map(|id| index.created(id) + 999_999_999).collect(),
            key: ids.clone().map(|id| index.key(id)).collect(),
            slot: &old.slot,
            children: &old.children,
            names: &old.names,
            volumes: &index.volumes,
            live: index.live,
        };
        let loaded = load_bytes(5, bincode::serialize(&v5).unwrap());
        assert_eq!(
            bincode::serialize(&loaded.save_view()).unwrap(),
            bincode::serialize(&index.save_view()).unwrap()
        );
        let file = loaded.find_path(Path::new("/v/a/renamed/file")).unwrap();
        assert_eq!((loaded.logical(file), loaded.created(file)), (u64::MAX, -6_000_000_000));
    }

    #[test]
    fn a_format_6_index_loads_with_every_value() {
        let index = unowned(churned()).compacted();
        let old = old_columns(&index);
        let ids = (0..index.capacity()).map(|i| EntryId(i as u32));
        let column = |values: Vec<u64>| {
            let mut c = U64Column::default();
            values.into_iter().for_each(|v| c.push(v));
            c
        };
        #[derive(Serialize)]
        struct V6<'a> {
            parent: &'a [u32],
            name_start: &'a [u32],
            name_len: &'a [u16],
            flags: &'a [u8],
            logical: U64Column,
            on_disk: U64Column,
            modified: Vec<i64>,
            created: U64Column,
            key: Vec<u64>,
            slot: &'a [u32],
            children: &'a [Vec<EntryId>],
            names: &'a str,
            volumes: &'a [Option<Volume>],
            live: usize,
        }
        let v6 = V6 {
            parent: &old.parent,
            name_start: &old.name_start,
            name_len: &old.name_len,
            flags: &old.flags,
            logical: column(ids.clone().map(|id| index.logical(id)).collect()),
            on_disk: column(ids.clone().map(|id| index.on_disk(id)).collect()),
            modified: ids.clone().map(|id| index.modified(id) + 123_456_789).collect(),
            created: column(ids.clone().map(|id| secs(index.created(id))).collect()),
            key: ids.clone().map(|id| index.key(id)).collect(),
            slot: &old.slot,
            children: &old.children,
            names: &old.names,
            volumes: &index.volumes,
            live: index.live,
        };
        let loaded = load_bytes(6, bincode::serialize(&v6).unwrap());
        assert_eq!(
            bincode::serialize(&loaded.save_view()).unwrap(),
            bincode::serialize(&index.save_view()).unwrap()
        );
        let big = loaded.find_path(Path::new("/v/a/big")).unwrap();
        assert_eq!((loaded.logical(big), loaded.on_disk(big)), (5 << 32, 5 << 32));
        assert_eq!(loaded.modified(big), 1_700_000_000_000_000_000);
    }

    fn sorted_names(index: &Index, dir: EntryId) -> Vec<String> {
        let mut names: Vec<String> = index.children(dir).map(|c| index.name(c).into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn children_added_moved_and_removed_after_a_load_are_followed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        churned().save(&path).unwrap();
        let mut index = Index::load(&path).unwrap();
        let root = index.find_path(Path::new("/v")).unwrap();
        let a = index.find_path(Path::new("/v/a")).unwrap();
        let b = index.find_path(Path::new("/v/b")).unwrap();
        let renamed = index.find_path(Path::new("/v/a/renamed")).unwrap();
        assert_eq!(sorted_names(&index, a), ["big", "renamed"]);
        assert!(!index.has_children(b));

        // New ids are far from a's run: they go aside and are still its children.
        let x = index.insert(a, "x", meta(false, 7));
        let y = index.insert(a, "y", meta(false, 8));
        assert_eq!(sorted_names(&index, a), ["big", "renamed", "x", "y"]);
        // A move out of the run and back into another folder, then into its own run again.
        index.rename(renamed, b, "renamed");
        assert_eq!(sorted_names(&index, a), ["big", "x", "y"]);
        assert_eq!(sorted_names(&index, b), ["renamed"]);
        index.rename(renamed, a, "back");
        assert_eq!(sorted_names(&index, a), ["back", "big", "x", "y"]);
        assert_eq!(sorted_names(&index, b), Vec::<String>::new());
        // Removing one aside child and one run child.
        index.remove_children(a, &[x, index.child_named(a, "big").unwrap()]);
        assert_eq!(sorted_names(&index, a), ["back", "y"]);
        assert_eq!(index.live_count(), 7);
        assert_eq!(index.entry_count(), 5);
        // Removing a folder removes what is beneath it, run and aside alike.
        index.remove(a);
        assert_eq!(sorted_names(&index, root), ["b"]);
        assert!(!index.is_live(y) && !index.is_live(renamed));
        assert_eq!(index.live_count(), 3);
        assert!(index.extra_children.is_empty());
        assert_eq!(
            bincode::serialize(&index.save_view()).unwrap(),
            bincode::serialize(&index.compacted()).unwrap()
        );
    }

    #[test]
    fn sizes_and_times_survive_moving_between_predicted_and_stored() {
        let mut index = Index::new();
        let v = index.add_volume(Path::new("/v"), "ext4", "uuid", meta(true, 0), SyncState::Walk);
        let root = index.volume(v).unwrap().root;
        let usual = EntryMeta {
            is_dir: false,
            logical: 5000,
            on_disk: 8192,
            modified: 1_700_000_000_000_000_000,
            created: 1_700_000_000_000_000_000,
            key: 9,
            hardlinked: false,
        };
        let f = index.insert(root, "f", usual);
        assert_eq!((index.on_disk(f), index.created(f)), (8192, 1_700_000_000_000_000_000));
        assert!(index.on_disk.get(f.index()).is_none() && index.created.get(f.index()).is_none());

        // Written again: the time moves, the creation time stays and is now an exception.
        let touched = EntryMeta {
            modified: 1_700_000_100_000_000_000,
            ..usual
        };
        index.update(f, touched);
        assert_eq!(
            (index.modified(f), index.created(f)),
            (1_700_000_100_000_000_000, 1_700_000_000_000_000_000)
        );
        // Compressed on disk, then sparse, then back to the usual allocation.
        index.update(f, EntryMeta { on_disk: 4096, ..touched });
        assert_eq!(index.on_disk(f), 4096);
        index.update(f, EntryMeta { on_disk: 0, ..touched });
        assert_eq!(index.on_disk(f), 0);
        index.update(f, EntryMeta { on_disk: 8192, ..touched });
        assert_eq!(index.on_disk(f), 8192);
        // An unknown creation time is kept apart from a known modification time.
        index.update(f, EntryMeta { created: 0, ..touched });
        assert_eq!(index.created(f), 0);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        index.save(&path).unwrap();
        let back = Index::load(&path).unwrap();
        let f = back.find_path(Path::new("/v/f")).unwrap();
        assert_eq!(back.meta(f), EntryMeta { created: 0, ..touched });
        // A folder's sizes are its own (0): nothing stored for it.
        assert!(back.on_disk.get(root.index()).is_none());
    }

    #[test]
    fn names_are_stored_once_and_renumbered_in_first_use_order_when_saved() {
        let mut index = Index::new();
        let v = index.add_volume(Path::new("/v"), "ext4", "uuid", meta(true, 0), SyncState::Walk);
        let root = index.volume(v).unwrap().root;
        let a = index.insert(root, "a", meta(true, 1));
        let b = index.insert(root, "b", meta(true, 2));
        let gone = index.insert(root, "only-here", meta(false, 3));
        for dir in [a, b] {
            index.insert(dir, "same.txt", meta(false, 4));
        }
        index.remove(gone);
        assert_eq!(index.names.len(), 5, "/v, a, b, only-here, same.txt");
        index.idle();
        assert!(index.names.lookup.is_none());
        // A name inserted after idle() is stored again until the save, which stores it once.
        index.insert(a, "b", meta(false, 5));
        assert_eq!(index.names.len(), 6, "/v, a, b, only-here, same.txt, b");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        index.save(&path).unwrap();
        let back = Index::load(&path).unwrap();
        assert_eq!(back.names.len(), 4, "the removed Entry's name is not saved");
        assert_eq!(back.live_count(), 6);
        assert_eq!(sorted_names(&back, back.find_path(Path::new("/v/a")).unwrap()), ["b", "same.txt"]);
    }

    #[test]
    fn names_inserted_after_a_load_are_saved_once_as_a_compacted_copy_holds_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        churned().save(&path).unwrap();
        let mut index = Index::load(&path).unwrap();
        let a = index.find_path(Path::new("/v/a")).unwrap();
        let b = index.find_path(Path::new("/v/b")).unwrap();
        // Names the loaded Index holds, and one new name twice.
        index.insert(b, "big", meta(false, 9));
        index.insert(a, "new", meta(false, 10));
        let moved = index.insert(b, "new", meta(true, 11));
        index.rename(moved, b, "a");
        index.idle();
        index.insert(moved, "new", meta(false, 12));
        assert_eq!(
            bincode::serialize(&index.save_view()).unwrap(),
            bincode::serialize(&index.compacted()).unwrap()
        );
        index.save(&path).unwrap();
        let back = Index::load(&path).unwrap();
        assert_eq!(back.names.len(), 8, "/v, a, b, big, renamed, file, /w, new");
        assert_eq!(sorted_names(&back, back.find_path(Path::new("/v/b")).unwrap()), ["a", "big"]);
    }

    #[test]
    fn a_loaded_index_holds_no_spare_capacity() {
        let mut index = Index::new();
        let v = index.add_volume(Path::new("/v"), "ext4", "uuid", meta(true, 0), SyncState::Walk);
        let root = index.volume(v).unwrap().root;
        // More than serde reserves up front (1 MiB of a column), so a column would grow.
        for n in 0..150_000 {
            let dir = index.insert(root, &format!("d{n}"), meta(true, 0));
            index.insert(dir, &format!("f{n}"), meta(false, n));
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        index.save(&path).unwrap();
        let back = Index::load(&path).unwrap();
        assert_eq!(back.parent.capacity(), back.parent.len());
        assert_eq!(back.name.capacity(), back.name.len());
        assert_eq!(back.child_first.capacity(), back.child_first.len());
        let store = &back.names.store;
        assert_eq!(store.text.capacity(), store.text.len());
        assert_eq!(store.blocks.capacity(), store.blocks.len());
        assert_eq!(store.lengths.0.capacity(), store.lengths.0.len());
    }

    fn owner(kind: OwnerKind, name: &str) -> Owner {
        Owner::new(kind, name, "test")
    }

    #[test]
    fn owners_are_inherited_from_the_nearest_root_and_survive_a_save() {
        let mut index = churned();
        let a = index.find_path(Path::new("/v/a")).unwrap();
        let renamed = index.find_path(Path::new("/v/a/renamed")).unwrap();
        let file = index.find_path(Path::new("/v/a/renamed/file")).unwrap();
        let big = index.find_path(Path::new("/v/a/big")).unwrap();
        let b = index.find_path(Path::new("/v/b")).unwrap();
        let v = index.find_path(Path::new("/v")).unwrap();
        let w = index.find_path(Path::new("/w")).unwrap();
        index.set_owners(w, vec![(w, owner(OwnerKind::System, "w"))]);
        index.set_owners(
            v,
            vec![
                (a, owner(OwnerKind::Game, "Factorio")),
                (renamed, owner(OwnerKind::Project, "renamed")),
            ],
        );
        let name_of = |index: &Index, id| index.owner_of(id).map(|(root, o)| (root, index.owner(o).name.clone()));
        assert_eq!(name_of(&index, file), Some((renamed, "renamed".to_owned())));
        assert_eq!(name_of(&index, big), Some((a, "Factorio".to_owned())));
        assert_eq!(name_of(&index, b), None);
        assert_eq!(name_of(&index, w), Some((w, "w".to_owned())));
        assert!(!index.owners_stale());

        // Detecting the Location again replaces its Owners and leaves the other Location's.
        index.set_owners(v, vec![(b, owner(OwnerKind::Program, "B"))]);
        assert_eq!(name_of(&index, file), None);
        assert_eq!(name_of(&index, b), Some((b, "B".to_owned())));
        assert_eq!(name_of(&index, w), Some((w, "w".to_owned())));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        index.save(&path).unwrap();
        let back = Index::load(&path).unwrap();
        assert!(!back.owners_stale());
        let b = back.find_path(Path::new("/v/b")).unwrap();
        let w = back.find_path(Path::new("/w")).unwrap();
        assert_eq!(name_of(&back, b), Some((b, "B".to_owned())));
        assert_eq!(name_of(&back, w), Some((w, "w".to_owned())));
        assert_eq!(back.owners.len(), 2, "unreferenced Owners are not saved");
        let mut roots: Vec<(EntryId, OwnerKind)> = back.owner_roots().map(|(id, o)| (id, back.owner(o).kind)).collect();
        roots.sort();
        assert_eq!(roots, [(b, OwnerKind::Program), (w, OwnerKind::System)]);
    }

    #[test]
    fn a_format_7_index_loads_without_owners_and_asks_for_detection() {
        let index = unowned(churned()).compacted();
        let v7 = IndexV7 {
            parent: index.parent.clone(),
            name: index.name.clone(),
            flags: index.flags.clone(),
            logical: index.logical.clone(),
            on_disk: index.on_disk.clone(),
            modified: index.modified.clone(),
            created: index.created.clone(),
            key: index.key.clone(),
            dirs: index.dirs.clone(),
            child_first: index.child_first.clone(),
            child_count: index.child_count.clone(),
            names: old_names(&index),
            volumes: index.volumes.clone(),
            live: index.live,
        };
        let loaded = load_bytes(7, bincode::serialize(&v7).unwrap());
        assert!(loaded.owners_stale());
        assert_eq!(loaded.owner_roots().count(), 0);
        assert_eq!(
            bincode::serialize(&loaded.save_view()).unwrap(),
            bincode::serialize(&index.save_view()).unwrap()
        );
    }

    /// `index`'s names stored whole, as formats 7 and 8 stored them.
    fn old_names(index: &Index) -> OldNames {
        let mut old = OldNames {
            starts: vec![0],
            bytes: String::new(),
        };
        index.names.store.for_each_in(0..index.names.store.len, |_, name| {
            old.bytes.push_str(name);
            old.starts.push(old.bytes.len() as u32);
        });
        old
    }

    /// Names front-coding has to get right: runs with shared prefixes across several blocks,
    /// prefixes that end inside a character, unicode, an empty name, and names whose lengths
    /// take more than one byte.
    fn awkward_names() -> Vec<String> {
        let long = "x".repeat(20_000);
        let mut names: Vec<String> = (0..40).map(|i| format!("IMG_2024{i:04}.jpg")).collect();
        names.extend([
            "é-accent".to_owned(),
            "è-accent".to_owned(),
            "日本語のファイル.txt".to_owned(),
            "日本語のフォルダ".to_owned(),
            String::new(),
            "unrelated".to_owned(),
            "🦀 crab".to_owned(),
            "🦀 crab 2".to_owned(),
            format!("{long}-a"),
            format!("{long}-b"),
            "z".repeat(200),
            "q".to_owned(),
        ]);
        names
    }

    /// Reads every name of `ids` back each way, last first, so most reads start a block afresh.
    fn assert_names(index: &Index, ids: &[EntryId], names: &[String]) {
        let mut reader = NameReader::default();
        for (&id, name) in ids.iter().zip(names).rev() {
            assert_eq!(index.name(id), name.as_str());
            assert_eq!(index.name_in(id, &mut reader), name.as_str());
            let mut out = String::from("before/");
            index.push_name(id, &mut out);
            assert_eq!(out, format!("before/{name}"));
        }
    }

    #[test]
    fn front_coded_names_read_back_every_way_and_survive_a_save() {
        let names = awkward_names();
        let mut index = Index::new();
        let v = index.add_volume(Path::new("/v"), "ext4", "uuid", meta(true, 0), SyncState::Walk);
        let root = index.volume(v).unwrap().root;
        let ids: Vec<EntryId> = names.iter().map(|n| index.insert(root, n, meta(false, 1))).collect();
        assert_names(&index, &ids, &names);
        assert_eq!(index.names.len(), names.len() + 1);
        let whole: usize = names.iter().map(String::len).sum();
        assert!(index.names.store.text.len() + 19_000 < whole, "shared prefixes are stored once");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.bin");
        index.save(&path).unwrap();
        let mut back = Index::load(&path).unwrap();
        let root = back.find_path(Path::new("/v")).unwrap();
        let ids: Vec<EntryId> = names.iter().map(|n| back.child_named(root, n).unwrap()).collect();
        assert_names(&back, &ids, &names);

        // Names added after a load continue the last block, coded against a name read back.
        let mut more = vec![String::from("IMG_20240040.jpg"), "IMG_20240003.jpg".into(), "日本語".into()];
        let before = back.names.len();
        let more_ids: Vec<EntryId> = more.iter().map(|n| back.insert(root, n, meta(false, 2))).collect();
        // A name the load read is stored again until the save, which stores each name once.
        assert_eq!(back.names.len(), before + 3);
        assert_names(&back, &more_ids, &more);
        let mut all = names;
        all.append(&mut more);
        let all_ids: Vec<EntryId> = ids.into_iter().chain(more_ids).collect();
        assert_names(&back, &all_ids, &all);
        assert_eq!(
            bincode::serialize(&back.save_view()).unwrap(),
            bincode::serialize(&back.compacted()).unwrap()
        );

        // A match path appends each name in place.
        let mut out = String::new();
        back.write_match_path(all_ids[41], &mut out, &mut Vec::new());
        assert_eq!(out, "/v/è-accent");
    }

    #[test]
    fn a_format_8_index_loads_with_its_names_front_coded() {
        let mut index = churned();
        let root = index.find_path(Path::new("/v")).unwrap();
        for name in awkward_names() {
            index.insert(root, &name, meta(false, 9));
        }
        let index = index.compacted();
        let v8 = IndexV8 {
            parent: index.parent.clone(),
            name: index.name.clone(),
            flags: index.flags.clone(),
            logical: index.logical.clone(),
            on_disk: index.on_disk.clone(),
            modified: index.modified.clone(),
            created: index.created.clone(),
            key: index.key.clone(),
            dirs: index.dirs.clone(),
            child_first: index.child_first.clone(),
            child_count: index.child_count.clone(),
            names: old_names(&index),
            volumes: index.volumes.clone(),
            live: index.live,
            owner: index.owner.clone(),
            owners: index.owners.clone(),
        };
        let loaded = load_bytes(8, bincode::serialize(&v8).unwrap());
        assert!(!loaded.owners_stale());
        assert_eq!(loaded.names.len(), index.names.len());
        for i in 0..index.capacity() {
            let id = EntryId(i as u32);
            assert_eq!(loaded.name(id), index.name(id));
        }
        assert_eq!(
            bincode::serialize(&loaded.save_view()).unwrap(),
            bincode::serialize(&index.save_view()).unwrap()
        );
        let file = loaded.find_path(Path::new("/v/a/renamed/file")).unwrap();
        assert_eq!(loaded.entry_owner(file).map(|o| o.name.as_str()), Some("c"));
    }
}
