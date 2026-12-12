//! Duplicates arranged by folder (#95), over a fixture tree searched for real.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use ve_core::{BitSet, EntryId, Index};
use ve_engine::duplicates_grouped::{Item, arrange};
use ve_scan::duplicates::{HashCache, HashProgress, find};
use ve_scan::{Progress, SharedIndex, VolumeInfo};

fn scanned(root: &Path) -> SharedIndex {
    let info = VolumeInfo {
        mount: root.to_path_buf(),
        identity: "uuid:grouped".into(),
        fs_type: "test".into(),
        label: String::new(),
        removable: true,
        network: false,
        read_only: false,
    };
    let index = SharedIndex::new(Index::new());
    let (added, failed) = ve_scan::reconcile(&index, std::slice::from_ref(&info), std::slice::from_ref(&info));
    assert!(failed.is_empty());
    ve_scan::sync(&index, added[0], &Progress::default()).unwrap();
    index
}

fn body(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

fn write(root: &Path, path: &str, seed: u8, len: usize) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body(seed, len)).unwrap();
}

/// Each row as the names under the root: a pair's two folders, or a group's file names. Names
/// join with `/` on every platform, so the expectations hold on Windows too (#148).
fn described(index: &Index, root: &Path, items: &[Item]) -> Vec<(String, u64)> {
    let rel = |id: EntryId| {
        let path = index.path(id);
        let parts: Vec<_> = path
            .strip_prefix(root)
            .unwrap()
            .iter()
            .map(|c| c.to_string_lossy().into_owned())
            .collect();
        parts.join("/")
    };
    items
        .iter()
        .map(|item| match item {
            Item::Folders { folders, .. } => (format!("{} + {}", rel(folders[0]), rel(folders[1])), item.wasted()),
            Item::Files(group) => {
                let mut names: Vec<String> = group.files.iter().map(|&id| rel(id)).collect();
                names.sort();
                (names.join(" + "), item.wasted())
            }
        })
        .collect()
}

/// photos/ and backup/ share three files; a/ and b/ share one large file only; c.bin sits
/// twice in one folder.
fn fixture(root: &Path) {
    for (name, seed) in [("1.jpg", 1), ("2.jpg", 2), ("3.jpg", 3)] {
        write(root, &format!("photos/{name}"), seed, 3000);
        write(root, &format!("backup/{name}"), seed, 3000);
    }
    write(root, "a/big.iso", 9, 20_000);
    write(root, "b/big.iso", 9, 20_000);
    write(root, "loose/c.bin", 7, 5000);
    write(root, "loose/c copy.bin", 7, 5000);
}

fn searched(root: &Path) -> (SharedIndex, Vec<ve_scan::duplicates::Group>) {
    let index = scanned(root);
    let none = BitSet::new(index.read().capacity());
    let (groups, _) = find(
        &index,
        &mut HashCache::default(),
        1,
        &none,
        &HashProgress::default(),
        &AtomicBool::new(false),
    );
    (index, groups)
}

#[test]
fn folders_sharing_copies_come_first_then_single_files_by_wasted_space() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fixture(&root);
    let (index, groups) = searched(&root);
    let index = index.read();
    let items = arrange(&index, &groups, |_| true);
    let got = described(&index, &root, &items);
    // The pair's folders are in Entry id order, which follows the walk: compare as a set.
    let pair = &got[0].0;
    assert!(pair == "backup + photos" || pair == "photos + backup", "{got:?}");
    assert_eq!(got[0].1, 9000, "one copy of each shared file");
    assert_eq!(
        got[1..],
        [
            ("a/big.iso + b/big.iso".to_owned(), 20_000),
            ("loose/c copy.bin + loose/c.bin".to_owned(), 5000),
        ],
        "a lone shared file is a file row, after every pair, largest first"
    );
    let Item::Folders { shared, .. } = &items[0] else {
        panic!("a pair first")
    };
    assert_eq!(shared.len(), 3);
    assert!(shared.iter().all(|s| s.copies[0].len() == 1 && s.copies[1].len() == 1));
}

#[test]
fn the_query_keeps_a_group_whole_when_any_copy_counts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fixture(&root);
    let (index, groups) = searched(&root);
    let index = index.read();
    let only_a = |id: EntryId| index.path(id).starts_with(root.join("a"));
    let items = arrange(&index, &groups, only_a);
    assert_eq!(described(&index, &root, &items), [("a/big.iso + b/big.iso".to_owned(), 20_000)]);
}

#[test]
fn copies_gone_from_the_index_leave_the_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fixture(&root);
    let (index, groups) = searched(&root);
    // backup/ trashed: the pair goes, and so do its groups (one copy left each).
    fs::remove_dir_all(root.join("backup")).unwrap();
    let volume = index.read().volumes().next().unwrap().0;
    ve_scan::sync(&index, volume, &Progress::default()).unwrap();
    let index = index.read();
    let items = arrange(&index, &groups, |_| true);
    let got = described(&index, &root, &items);
    assert_eq!(
        got,
        [
            ("a/big.iso + b/big.iso".to_owned(), 20_000),
            ("loose/c copy.bin + loose/c.bin".to_owned(), 5000),
        ]
    );
}
