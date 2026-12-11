//! The rows: synthetic Entries (a name and a size each), and their sorted orders.
//!
//! Names live in one arena (`text` plus offsets) so 10M of them cost about 250 MB and no
//! allocation per row. Sorting builds a new order and its inverse off the UI thread.

use std::cmp::Ordering;

use rayon::prelude::*;

const WORDS: [&str; 32] = [
    "alpha", "build", "cache", "delta", "draft", "photo", "index", "kernel", "log", "media", "notes", "object", "pack", "query", "report",
    "scan", "shader", "target", "thumb", "trace", "update", "video", "wheel", "xml", "year", "zip", "backup", "config", "data", "export",
    "font", "game",
];
const EXTS: [&str; 8] = ["txt", "png", "rs", "json", "mp4", "pdf", "o", "log"];

/// A deterministic 64-bit mix, so row `id` always has the same name and size.
fn mix(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

pub struct Table {
    text: String,
    /// `ends[id]` is where row `id`'s name ends in `text`; it starts at `ends[id - 1]`.
    ends: Vec<u32>,
    sizes: Vec<u64>,
}

impl Table {
    pub fn generate(rows: usize) -> Table {
        let mut text = String::with_capacity(rows * 24);
        let mut ends = Vec::with_capacity(rows);
        let mut sizes = Vec::with_capacity(rows);
        for id in 0..rows as u64 {
            let h = mix(id);
            let w1 = WORDS[(h & 31) as usize];
            let w2 = WORDS[((h >> 5) & 31) as usize];
            let ext = EXTS[((h >> 10) & 7) as usize];
            use std::fmt::Write;
            let _ = write!(text, "{w1}-{w2}-{}.{ext}", (h >> 13) % 100_000);
            ends.push(u32::try_from(text.len()).expect("names fit in 4 GB"));
            // Sizes spread over 0..4 GB, skewed small as real files are.
            sizes.push((h >> 32) >> ((h >> 16) & 31));
        }
        Table { text, ends, sizes }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn name(&self, id: u32) -> &str {
        let id = id as usize;
        let start = if id == 0 { 0 } else { self.ends[id - 1] as usize };
        &self.text[start..self.ends[id] as usize]
    }

    pub fn size(&self, id: u32) -> u64 {
        self.sizes[id as usize]
    }

    /// The rows in `by` order. Ties keep id order, so a sort is deterministic.
    pub fn sorted(&self, by: Sort) -> Order {
        let mut rows: Vec<u32> = (0..self.len() as u32).collect();
        let cmp = |a: &u32, b: &u32| -> Ordering {
            let o = match by.column {
                Column::Name => self.name(*a).cmp(self.name(*b)),
                Column::Size => self.size(*a).cmp(&self.size(*b)),
            };
            let o = if by.descending { o.reverse() } else { o };
            o.then(a.cmp(b))
        };
        rows.par_sort_unstable_by(cmp);
        Order::new(rows)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: Column,
    pub descending: bool,
}

/// Which row sits at each position, and the reverse.
pub struct Order {
    /// `rows[pos]` is the id shown at `pos`.
    pub rows: Vec<u32>,
    /// `pos_of[id]` is where row `id` is shown.
    pub pos_of: Vec<u32>,
}

impl Order {
    pub fn identity(len: usize) -> Order {
        Order::new((0..len as u32).collect())
    }

    fn new(rows: Vec<u32>) -> Order {
        let mut pos_of = vec![0u32; rows.len()];
        for (pos, &id) in rows.iter().enumerate() {
            pos_of[id as usize] = pos as u32;
        }
        Order { rows, pos_of }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_deterministic_and_named() {
        let a = Table::generate(1000);
        let b = Table::generate(1000);
        assert_eq!(a.name(999), b.name(999));
        assert_eq!(a.size(7), b.size(7));
        assert!(a.name(0).contains('.'), "{}", a.name(0));
    }

    #[test]
    fn a_sort_orders_rows_and_inverts() {
        let t = Table::generate(5000);
        for column in [Column::Name, Column::Size] {
            for descending in [false, true] {
                let o = t.sorted(Sort { column, descending });
                for w in o.rows.windows(2) {
                    let ord = match column {
                        Column::Name => t.name(w[0]).cmp(t.name(w[1])),
                        Column::Size => t.size(w[0]).cmp(&t.size(w[1])),
                    };
                    let ord = if descending { ord.reverse() } else { ord };
                    assert_ne!(ord, Ordering::Greater, "{column:?} {descending}");
                }
                for (pos, &id) in o.rows.iter().enumerate() {
                    assert_eq!(o.pos_of[id as usize] as usize, pos);
                }
            }
        }
    }
}
