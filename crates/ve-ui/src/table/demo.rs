//! The `table` scene's rows: 200,000 synthetic Entries (name, kind, size), for the table's
//! frame-time check (#88) before a page lists real ones. Only that scene draws them.

use std::borrow::Cow;
use std::sync::Arc;

use rune::{El, col};
use ve_engine::ui::Selection as Inspected;

use super::{Column, Rows, Table};
use crate::state::State;
use crate::theme::{self, Palette};

/// Rows in the `table` scene.
pub const ROWS: usize = 200_000;

const WORDS: [&str; 32] = [
    "alpha", "build", "cache", "delta", "draft", "photo", "index", "kernel", "log", "media", "notes", "object", "pack", "query", "report",
    "scan", "shader", "target", "thumb", "trace", "update", "video", "wheel", "xml", "year", "zip", "backup", "config", "data", "export",
    "font", "game",
];
const EXTS: [&str; 8] = ["txt", "png", "rs", "json", "mp4", "pdf", "o", "log"];

pub const COLUMNS: &[Column] = &[
    Column {
        title: "Name",
        width: None,
        end: false,
        bar: false,
    },
    Column {
        title: "Kind",
        width: Some(96.0),
        end: false,
        bar: false,
    },
    Column {
        title: "Size",
        width: Some(160.0),
        end: true,
        bar: true,
    },
];

/// A deterministic 64-bit mix, so row `id` always has the same name and size.
fn mix(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

pub struct Demo {
    names: Vec<String>,
    exts: Vec<u8>,
    sizes: Vec<u64>,
    largest: u64,
}

impl Demo {
    pub fn new(rows: usize) -> Demo {
        let (mut names, mut exts, mut sizes) = (Vec::with_capacity(rows), Vec::with_capacity(rows), Vec::with_capacity(rows));
        for id in 0..rows as u64 {
            let h = mix(id);
            let ext = ((h >> 10) & 7) as u8;
            names.push(format!(
                "{}-{}-{}.{}",
                WORDS[(h & 31) as usize],
                WORDS[((h >> 5) & 31) as usize],
                (h >> 13) % 100_000,
                EXTS[ext as usize]
            ));
            exts.push(ext);
            // Sizes up to 4 GB, skewed small as real files are.
            sizes.push((h >> 32) >> ((h >> 16) & 31));
        }
        let largest = sizes.iter().copied().max().unwrap_or(0);
        Demo {
            names,
            exts,
            sizes,
            largest,
        }
    }
}

impl Rows for Demo {
    fn len(&self) -> usize {
        self.names.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let id = id as usize;
        match col {
            0 => Cow::Borrowed(&self.names[id]),
            1 => Cow::Borrowed(EXTS[self.exts[id] as usize]),
            _ => Cow::Owned(ve_engine::format::size(self.sizes[id])),
        }
    }

    fn bar(&self, id: u32) -> f32 {
        if self.largest == 0 {
            return 0.0;
        }
        (self.sizes[id as usize] as f64 / self.largest as f64) as f32
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let mut ids: Vec<u32> = (0..self.names.len() as u32).collect();
        // Ties keep id order, so a sort is deterministic.
        ids.sort_unstable_by(|&a, &b| {
            let (x, y) = (a as usize, b as usize);
            let o = match col {
                0 => self.names[x].cmp(&self.names[y]),
                1 => EXTS[self.exts[x] as usize].cmp(EXTS[self.exts[y] as usize]),
                _ => self.sizes[x].cmp(&self.sizes[y]),
            };
            if descending { o.reverse() } else { o }.then(a.cmp(&b))
        });
        ids
    }

    fn inspect(&self, id: u32) -> Inspected {
        let name = self.names[id as usize].clone();
        Inspected {
            kind: "Entry",
            id: format!("/demo/{name}"),
            name,
        }
    }
}

/// The `table` scene's table.
pub fn table(rows: usize) -> Table {
    Table::new("table/demo", COLUMNS, Arc::new(Demo::new(rows)))
}

/// Puts the demo table under a page's body while the `table` scene set it.
pub fn page(body: El, s: &State, p: &Palette) -> El {
    if s.table_demo.is_none() {
        return body;
    }
    col().w_full().grow(1.0).min_h(0.0).gap(theme::GAP).child(body).child(super::view(
        s,
        |s| s.table_demo.as_ref(),
        |s| s.table_demo.as_mut(),
        p,
    ))
}
