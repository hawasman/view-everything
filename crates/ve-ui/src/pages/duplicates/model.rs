//! What the Duplicates page shows, read off the UI thread: the Engine's latest Duplicates arranged
//! by folder (`ve_engine::duplicates_grouped`, #95) under the Query, with every name and path
//! resolved, and how far a running search has got. Also the table's rows over them.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rune::AppHandle;
use ve_core::{EntryId, Index};
use ve_engine::duplicates_grouped::{self, Item};
use ve_engine::format::{count, size};
use ve_engine::tasks::TaskKind;
use ve_engine::ui::{Page, Selection};
use ve_engine::{Engine, refresh_duplicates};

use crate::state::State;
use crate::table::{Column, Rows};

/// How often the reader looks at the Engine.
const TICK: Duration = Duration::from_millis(300);

/// One side of a row: what "Keep" keeps. A folder of a pair, or one copy of a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    /// The folder, or the copy's own path.
    pub path: PathBuf,
    /// The copies on this side.
    pub copies: Vec<(EntryId, PathBuf)>,
}

/// Set in a file row's key: a pair's never has it (Entry ids are 32 bits).
const FILE_KEY: u64 = 1 << 63;

/// One row: a pair of folders sharing copies, or one file's copies.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// What the row stands for across readings: a pair's two folders, a file's first copy.
    pub key: u64,
    /// Two folders, rather than one file's copies.
    pub folders: bool,
    pub title: String,
    /// Where it is: the pair's or the copy's folder.
    pub place: String,
    /// For a pair, the files the folders share; for a file, 1.
    pub files: usize,
    pub copies: usize,
    /// For a pair, the bytes the folders share; for a file, every copy but one.
    pub wasted: u64,
    pub sides: Vec<Side>,
}

impl Row {
    /// "2 folders" or "File", as the Kind column says.
    pub fn kind(&self) -> &'static str {
        if self.folders { "2 folders" } else { "File" }
    }

    /// The side Keep starts on: the original, not a copy of it. A side whose own name reads as a
    /// copy ("… copy", "… (backup)", "… (2)") loses to one that doesn't; then the shortest path
    /// wins (a copy usually adds to the name or sits deeper); then the first.
    pub fn original(&self) -> usize {
        let rank = |s: &Side| (looks_like_a_copy(&s.path), s.path.as_os_str().len());
        (0..self.sides.len()).min_by_key(|&i| rank(&self.sides[i])).unwrap_or(0)
    }

    /// Every copy outside side `kept`: what Trash others takes.
    pub fn others(&self, kept: usize) -> Vec<EntryId> {
        let others = self.sides.iter().enumerate().filter(|&(i, _)| i != kept);
        others.flat_map(|(_, s)| s.copies.iter().map(|&(id, _)| id)).collect()
    }
}

/// Whether `path`'s own name (its stem, for a file) reads as a copy of another: it ends in
/// "copy" or "backup" (a number after it allowed: "copy 2"), or brackets holding one of them or a
/// number ("(2)").
fn looks_like_a_copy(path: &std::path::Path) -> bool {
    let Some(stem) = path.file_stem() else { return false };
    let stem = stem.to_string_lossy().trim().to_lowercase();
    let marker = |w: &str| w.ends_with("copy") || w.ends_with("backup");
    if let Some(inner) = stem
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once('('))
        .map(|(_, inner)| inner.trim())
        && (marker(inner) || (!inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit())))
    {
        return true;
    }
    marker(stem.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, ' ' | '-' | '_')))
}

/// A search's place: (stage, done, total) while files are hashed.
pub type Progress = (u64, u64, u64);

/// One reading of the Duplicates.
#[derive(Clone, Default, PartialEq)]
pub struct Look {
    pub rows: Arc<Vec<Row>>,
    /// (search version, Index generation, View) the rows were arranged from.
    pub from: (u64, u64, Option<u64>),
    /// A search ran at least once.
    pub searched: bool,
    pub hashing: bool,
    pub paused: bool,
    pub progress: Option<Progress>,
    /// Files the latest search left out because of the Duplicate Exclusions.
    pub skipped: u64,
    pub exclusion_error: Option<String>,
}

/// Starts the reader: a thread that hands the window each changed [`Look`]. It asks for a search
/// only while `active` (the page is shown), as rc.1 did when drawing the page.
pub fn start(engine: Arc<Engine>, app: AppHandle<State>) {
    let active = Arc::new(AtomicBool::new(false));
    let shared_flag = active.clone();
    app.update(move |s, _| s.duplicates.active = shared_flag);
    std::thread::Builder::new()
        .name("ve-ui duplicates".into())
        .spawn(move || {
            let mut shown = Look::default();
            loop {
                let next = read(&engine, active.load(Ordering::Relaxed), &shown);
                if next != shown {
                    shown = next.clone();
                    app.update_if(move |s, tx| {
                        super::take(s, next, tx);
                        s.page == Page::Duplicates
                    });
                }
                std::thread::sleep(TICK);
            }
        })
        .expect("spawning the Duplicates' reader");
}

/// Reads the Duplicates now. The rows are arranged again only when the search, the Index or the
/// View moved on.
fn read(engine: &Engine, active: bool, last: &Look) -> Look {
    let shared = &engine.shared;
    if active {
        refresh_duplicates(shared);
    }
    let state = shared.duplicates.lock().clone();
    let view = shared.view.lock().clone();
    let hashing = shared.hashing_now();
    let progress = &shared.hash_progress;
    let progress = hashing.then(|| {
        (
            progress.stage.load(Ordering::Relaxed),
            progress.done.load(Ordering::Relaxed),
            progress.total.load(Ordering::Relaxed),
        )
    });
    let index = shared.index.read();
    let from = (state.version, index.generation(), view.as_ref().map(|v| v.id));
    let rows = if from == last.from && last.searched == state.generation.is_some() {
        last.rows.clone()
    } else {
        let shown = |id: EntryId| view.as_ref().is_none_or(|v| v.filter.is_counted(id));
        let items = duplicates_grouped::arrange(&index, &state.groups, shown);
        let rows: Vec<Row> = items.iter().map(|item| row(&index, item)).collect();
        // The Index moves on with every live change: rows that came out the same stay the same
        // `Arc`, so the table is not rebuilt.
        if rows == *last.rows { last.rows.clone() } else { Arc::new(rows) }
    };
    Look {
        rows,
        from,
        searched: state.generation.is_some(),
        hashing,
        paused: shared.tasks.is_paused(TaskKind::DuplicateSearch),
        progress,
        skipped: state.skipped,
        exclusion_error: state.exclusion_error,
    }
}

/// An arranged item with its names and paths.
pub fn row(index: &Index, item: &Item) -> Row {
    let path = |id: EntryId| index.path(id);
    let copies = item.copies();
    match item {
        Item::Folders { folders, shared } => {
            let sides = (0..2)
                .map(|i| Side {
                    path: path(folders[i]),
                    copies: shared.iter().flat_map(|s| s.copies[i].iter().map(|&id| (id, path(id)))).collect(),
                })
                .collect();
            let name = |id| index.display_name(id).into_owned();
            Row {
                key: (u64::from(folders[0].0) << 32) | u64::from(folders[1].0),
                folders: true,
                title: format!("{} and {}", name(folders[0]), name(folders[1])),
                place: common_parent(&path(folders[0]), &path(folders[1])),
                files: shared.len(),
                copies: copies.len(),
                wasted: item.wasted(),
                sides,
            }
        }
        Item::Files(group) => {
            let sides: Vec<Side> = group
                .files
                .iter()
                .map(|&id| {
                    let p = path(id);
                    Side {
                        path: p.clone(),
                        copies: vec![(id, p)],
                    }
                })
                .collect();
            Row {
                // Marked apart from a pair's key (its two folders).
                key: FILE_KEY | u64::from(copies[0].0),
                folders: false,
                title: index.display_name(group.files[0]).into_owned(),
                place: sides[0].path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
                files: 1,
                copies: copies.len(),
                wasted: item.wasted(),
                sides,
            }
        }
    }
}

/// The folder holding both `a` and `b`, as text.
fn common_parent(a: &std::path::Path, b: &std::path::Path) -> String {
    let mut common = PathBuf::new();
    for (x, y) in a.components().zip(b.components()) {
        if x != y {
            break;
        }
        common.push(x);
    }
    common.display().to_string()
}

/// The table's columns: Name, Kind, Copies, Wasted.
pub const COLUMNS: &[Column] = &[
    Column {
        title: "Name",
        width: None,
        end: false,
        bar: false,
    },
    Column {
        title: "Kind",
        width: Some(110.0),
        end: false,
        bar: false,
    },
    Column {
        title: "Duplicates",
        width: Some(90.0),
        end: true,
        bar: false,
    },
    Column {
        title: "Wasted",
        width: Some(150.0),
        end: true,
        bar: true,
    },
];

/// The Wasted column, by which the page sorts first.
pub const WASTED: usize = 3;

/// The table's rows over one [`Look`].
pub struct DupRows {
    pub rows: Arc<Vec<Row>>,
    /// The largest Wasted, for the bars.
    most: u64,
}

impl DupRows {
    pub fn new(rows: Arc<Vec<Row>>) -> DupRows {
        let most = rows.iter().map(|r| r.wasted).max().unwrap_or(0);
        DupRows { rows, most }
    }

    pub fn get(&self, id: u32) -> &Row {
        &self.rows[id as usize]
    }
}

impl Rows for DupRows {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let r = self.get(id);
        match col {
            0 => Cow::Borrowed(&r.title),
            1 => Cow::Borrowed(r.kind()),
            2 => Cow::Owned(count(r.copies as u64)),
            _ => Cow::Owned(size(r.wasted)),
        }
    }

    fn bar(&self, id: u32) -> f32 {
        if self.most == 0 {
            return 0.0;
        }
        self.get(id).wasted as f32 / self.most as f32
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let mut ids: Vec<u32> = (0..self.rows.len() as u32).collect();
        match col {
            0 => ids.sort_by_cached_key(|&i| self.get(i).title.to_lowercase()),
            1 => ids.sort_by_key(|&i| !self.get(i).folders),
            2 => ids.sort_by_key(|&i| self.get(i).copies),
            // Pairs of folders first, each part by wasted space, as the Engine arranged them.
            _ => ids.sort_by_key(|&i| (self.get(i).folders, self.get(i).wasted)),
        }
        if descending {
            ids.reverse();
        }
        ids
    }

    fn inspect(&self, id: u32) -> Selection {
        let r = self.get(id);
        Selection {
            kind: "Duplicates",
            id: r.place.clone(),
            name: r.title.clone(),
        }
    }

    fn same(&self, id: u32) -> u64 {
        self.get(id).key
    }
}
