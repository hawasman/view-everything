//! Multi-select over the rows: a bit per row id, so it survives a sort, plus the anchor and
//! cursor positions that Shift ranges and the keyboard work from.
//!
//! Every change costs what it changes: extending a range by one row sets one bit, however long
//! the range already is; Select all fills words. A range of many rows (Shift+End at the top of
//! 10M) sets its bits on every core, since its rows' ids are scattered after a sort.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use rayon::prelude::*;

use crate::table::Order;

/// Ranges longer than this set their bits in parallel.
const PARALLEL: usize = 1 << 16;

pub struct Selection {
    bits: Vec<AtomicU64>,
    len: usize,
    count: usize,
    /// Where Shift ranges start: the last row clicked or moved to without Shift.
    anchor: Option<usize>,
    /// The row the keyboard is on.
    cursor: Option<usize>,
    /// The positions the current Shift range covers (it contains `anchor`).
    range: Option<Range<usize>>,
    /// Whether rows outside `range` are selected (Ctrl+clicked before the range began).
    others: bool,
}

impl Selection {
    pub fn new(len: usize) -> Selection {
        let bits = (0..len.div_ceil(64)).map(|_| AtomicU64::new(0)).collect();
        Selection {
            bits,
            len,
            count: 0,
            anchor: None,
            cursor: None,
            range: None,
            others: false,
        }
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn is_selected(&self, id: u32) -> bool {
        self.bits[id as usize / 64].load(Relaxed) & (1 << (id % 64)) != 0
    }

    fn set(&mut self, id: u32, on: bool) {
        let (word, bit) = (self.bits[id as usize / 64].get_mut(), 1u64 << (id % 64));
        if (*word & bit != 0) != on {
            *word ^= bit;
            if on { self.count += 1 } else { self.count -= 1 }
        }
    }

    fn fill_words(&mut self, value: u64) {
        for w in &mut self.bits {
            *w.get_mut() = value;
        }
    }

    pub fn clear(&mut self) {
        self.fill_words(0);
        self.count = 0;
        self.range = None;
    }

    /// A plain click or arrow key: only `pos` is selected.
    pub fn select_only(&mut self, order: &Order, pos: usize) {
        self.clear();
        self.set(order.rows[pos], true);
        self.anchor = Some(pos);
        self.cursor = Some(pos);
    }

    /// Ctrl+click or Ctrl+Space: `pos` flips, the rest stays.
    pub fn toggle(&mut self, order: &Order, pos: usize) {
        let id = order.rows[pos];
        self.set(id, !self.is_selected(id));
        self.anchor = Some(pos);
        self.cursor = Some(pos);
        self.range = None;
    }

    /// Ctrl+arrow: the cursor moves, the selection and the anchor stay.
    pub fn move_cursor(&mut self, pos: usize) {
        self.cursor = Some(pos);
    }

    /// Shift+click or Shift+arrow: the rows from the anchor to `pos` are selected. With `keep`
    /// (Ctrl held too) the range only adds: rows selected outside it, or left as it shrinks,
    /// stay; otherwise they are dropped.
    pub fn extend_to(&mut self, order: &Order, pos: usize, keep: bool) {
        let anchor = *self.anchor.get_or_insert(pos);
        let new = anchor.min(pos)..anchor.max(pos) + 1;
        let old = match self.range.clone() {
            Some(r) => r,
            None => {
                let anchor_on = usize::from(self.is_selected(order.rows[anchor]));
                self.others = self.count > anchor_on;
                anchor..anchor
            }
        };
        let removed: usize = minus(&old, &new).iter().map(ExactSizeIterator::len).sum();
        let added: usize = minus(&new, &old).iter().map(ExactSizeIterator::len).sum();
        if !keep && new.len() == self.len {
            // Shift+End from the top, say: every row, a word at a time.
            self.select_all();
            self.others = false;
        } else if !keep && (self.others || removed + added > new.len()) {
            // The selection is the range alone afterwards, and setting it afresh costs less
            // than changing the old one (or rows outside the old range must go).
            self.clear();
            self.others = false;
            self.fill(order, new.clone(), true);
        } else {
            if !keep {
                for r in minus(&old, &new) {
                    self.fill(order, r, false);
                }
            }
            for r in minus(&new, &old) {
                self.fill(order, r, true);
            }
        }
        self.range = Some(new);
        self.cursor = Some(pos);
    }

    fn fill(&mut self, order: &Order, positions: Range<usize>, on: bool) {
        let ids = &order.rows[positions];
        if ids.len() < PARALLEL {
            for &id in ids {
                self.set(id, on);
            }
            return;
        }
        let bits = &self.bits;
        let changed: usize = ids
            .par_iter()
            .map(|&id| {
                let (word, bit) = (&bits[id as usize / 64], 1u64 << (id % 64));
                let old = if on {
                    word.fetch_or(bit, Relaxed)
                } else {
                    word.fetch_and(!bit, Relaxed)
                };
                usize::from((old & bit != 0) != on)
            })
            .sum();
        if on { self.count += changed } else { self.count -= changed }
    }

    /// Ctrl+A.
    pub fn select_all(&mut self) {
        self.fill_words(u64::MAX);
        if !self.len.is_multiple_of(64) {
            *self.bits.last_mut().unwrap().get_mut() = (1u64 << (self.len % 64)) - 1;
        }
        self.count = self.len;
        self.range = None;
    }

    /// After a sort: the cursor stays on its row, which becomes the anchor.
    pub fn reorder(&mut self, order: &Order, old: &Order) {
        self.cursor = self.cursor.map(|p| order.pos_of[old.rows[p] as usize] as usize);
        self.anchor = self.cursor;
        self.range = None;
    }
}

/// `a` without `b`, as up to two ranges (`b` and `a` overlap or touch, sharing the anchor).
fn minus(a: &Range<usize>, b: &Range<usize>) -> [Range<usize>; 2] {
    [a.start..a.end.min(b.start).max(a.start), a.start.max(b.end).min(a.end)..a.end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::Order;

    fn selected(s: &Selection, o: &Order) -> Vec<usize> {
        (0..o.rows.len()).filter(|&p| s.is_selected(o.rows[p])).collect()
    }

    #[test]
    fn shift_ranges_grow_and_shrink_from_the_anchor() {
        let o = Order::identity(100);
        let mut s = Selection::new(100);
        s.select_only(&o, 10);
        s.extend_to(&o, 14, false);
        assert_eq!(selected(&s, &o), vec![10, 11, 12, 13, 14]);
        s.extend_to(&o, 12, false);
        assert_eq!(selected(&s, &o), vec![10, 11, 12]);
        s.extend_to(&o, 8, false);
        assert_eq!(selected(&s, &o), vec![8, 9, 10]);
        assert_eq!(s.count(), 3);
    }

    #[test]
    fn ctrl_keeps_other_rows_and_plain_shift_drops_them() {
        let o = Order::identity(100);
        let mut s = Selection::new(100);
        s.select_only(&o, 1);
        s.toggle(&o, 50);
        s.extend_to(&o, 52, true);
        assert_eq!(selected(&s, &o), vec![1, 50, 51, 52]);
        s.toggle(&o, 70);
        s.extend_to(&o, 71, false);
        assert_eq!(selected(&s, &o), vec![70, 71]);
        assert_eq!(s.count(), 2);
    }

    #[test]
    fn select_all_counts_every_row_and_clear_none() {
        let mut s = Selection::new(130);
        s.select_all();
        assert_eq!(s.count(), 130);
        assert!(s.is_selected(129));
        s.clear();
        assert_eq!(s.count(), 0);
    }

    #[test]
    fn a_long_range_over_sorted_rows_counts_every_row_it_sets() {
        let t = crate::table::Table::generate(200_000);
        let o = t.sorted(crate::table::Sort {
            column: crate::table::Column::Size,
            descending: false,
        });
        let mut s = Selection::new(200_000);
        s.select_only(&o, 0);
        s.extend_to(&o, 199_999, false);
        assert_eq!(s.count(), 200_000);
        assert!((0..200_000).all(|id| s.is_selected(id)));
        s.extend_to(&o, 100_000, false);
        assert_eq!(s.count(), 100_001);
        assert_eq!(selected(&s, &o), (0..=100_000).collect::<Vec<_>>());
        s.extend_to(&o, 0, false);
        assert_eq!(selected(&s, &o), vec![0]);
        assert_eq!(s.count(), 1);
    }

    #[test]
    fn the_cursor_follows_its_row_through_a_sort() {
        let old = Order::identity(10);
        let mut s = Selection::new(10);
        s.select_only(&old, 3);
        let reversed = crate::table::Table::generate(10);
        let new = reversed.sorted(crate::table::Sort {
            column: crate::table::Column::Size,
            descending: true,
        });
        s.reorder(&new, &old);
        let pos = s.cursor().unwrap();
        assert_eq!(new.rows[pos], 3);
        assert!(s.is_selected(new.rows[pos]));
    }
}
