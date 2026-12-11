//! A synthetic Index for the spike: nested folders with sizes spread over several orders of
//! magnitude, so the Treemap has thousands of tiles to draw at every zoom level. (The
//! `gen_index` Index of 50k equal folders lays out as a single tile; see docs/measuring-memory.md.)

use std::path::Path;
use ve_core::{EntryMeta, Index, SyncState};

/// Folders per level above the files: Areas, then Projects in each, then Packages in each.
const FANOUT: [usize; 3] = [16, 40, 40];

/// Extensions spread over every Category of the built-in Category map.
const EXTS: [&str; 16] = [
    "mp4", "mkv", "jpg", "png", "mp3", "flac", "zip", "tar", "rs", "py", "pdf", "docx", "exe", "so", "log", "bin",
];

/// A well-mixed hash of `n` (splitmix64).
fn mix(n: u64) -> u64 {
    let mut z = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// A file size between 1 KiB and 4 GiB times its Project's `weight` (1 to 32), mostly small: a few
/// large files dominate each folder.
fn file_size(n: u64, weight: u64) -> u64 {
    let u = (mix(n) >> 11) as f64 / (1u64 << 53) as f64;
    let (lo, hi) = (1024f64.ln(), (4u64 << 30) as f64);
    ((lo + u.powi(4) * (hi.ln() - lo)).exp() as u64).max(1) * weight
}

/// An Index of `total` live Entries (the Location's root included) on one Location,
/// `/synthetic`: three levels of folders, files spread evenly over the deepest.
pub fn index(total: usize) -> Index {
    let dir = EntryMeta {
        is_dir: true,
        ..Default::default()
    };
    let mut index = Index::new();
    let volume = index.add_volume(Path::new("/synthetic"), "ext4", "synthetic", dir, SyncState::Walk);
    let root = index.volume(volume).unwrap().root;
    let [areas, projects, packages] = FANOUT;
    let leaves = areas * projects * packages;
    let folders = areas + areas * projects + leaves;
    // The root counts as one live Entry.
    let files = total.saturating_sub(folders + 1);
    let mut n = 0u64;
    let mut leaf = 0usize;
    for a in 0..areas {
        let area = index.insert(root, &format!("area-{a}"), dir);
        for p in 0..projects {
            let project = index.insert(area, &format!("project-{a}-{p}"), dir);
            // Some Projects are much larger than others.
            let weight = 1 << (mix((a * projects + p) as u64 ^ 0xabcd) % 6);
            for k in 0..packages {
                let package = index.insert(project, &format!("package-{a}-{p}-{k}"), dir);
                // Spread the files evenly; the first `files % leaves` folders take one more.
                let here = files / leaves + usize::from(leaf < files % leaves);
                for _ in 0..here {
                    let size = file_size(n, weight);
                    let meta = EntryMeta {
                        logical: size,
                        on_disk: size.div_ceil(4096) * 4096,
                        modified: 1_700_000_000_000_000_000 + n as i64 * 1_000_000_000,
                        key: n + 1,
                        ..Default::default()
                    };
                    index.insert(
                        package,
                        &format!("file-{n}.{}", EXTS[(mix(n ^ 7) % EXTS.len() as u64) as usize]),
                        meta,
                    );
                    n += 1;
                }
                leaf += 1;
            }
        }
    }
    index.idle();
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_holds_the_entries_asked_for() {
        let index = index(40_000);
        assert_eq!(index.live_count(), 40_000);
    }

    #[test]
    fn sizes_span_orders_of_magnitude() {
        let sizes: Vec<u64> = (0..10_000).map(|n| file_size(n, 1)).collect();
        let (min, max) = (*sizes.iter().min().unwrap(), *sizes.iter().max().unwrap());
        assert!(min >= 1024 && max > min * 100_000, "{min}..{max}");
    }
}
