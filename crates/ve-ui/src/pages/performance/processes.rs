//! The Processes table's rows: the Moment's process table on the shared table, sortable by
//! every column, unknown values last whichever the direction.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::sync::Arc;

use ve_engine::perf::{Io, Process, Processes};
use ve_engine::ui::Selection;

use super::format::{bytes, io_rate, process_share};
use crate::table::{Column, Rows, Sort};

const fn column(title: &'static str, width: Option<f32>, end: bool) -> Column {
    Column {
        title,
        width,
        end,
        bar: false,
    }
}

pub const COLUMNS: &[Column] = &[
    column("Name", None, false),
    column("PID", Some(80.0), true),
    column("CPU", Some(80.0), true),
    column("Memory", Some(100.0), true),
    column("Read", Some(100.0), true),
    column("Write", Some(100.0), true),
];

pub const CPU: usize = 2;

/// Busiest first, as rc.1 opened.
pub const FIRST_SORT: Sort = Sort {
    col: CPU,
    descending: true,
};

/// The rows: row `id` is `table.list[id]`.
pub struct ProcessRows {
    pub table: Option<Arc<Processes>>,
}

impl ProcessRows {
    fn list(&self) -> &[Process] {
        self.table.as_ref().map_or(&[], |t| &t.list)
    }
}

/// Unknown values sort after known ones whichever the direction.
fn known_first<T: PartialOrd>(a: Option<T>, b: Option<T>, descending: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) if descending => b.partial_cmp(&a).unwrap_or(Ordering::Equal),
        (Some(a), Some(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

/// Compared without allocating: ties fall back to the name for every column.
fn by_name(a: &Process, b: &Process) -> Ordering {
    fn lower(p: &Process) -> impl Iterator<Item = char> + '_ {
        p.name.chars().flat_map(char::to_lowercase)
    }
    lower(a).cmp(lower(b)).then(a.id.cmp(&b.id))
}

impl Rows for ProcessRows {
    fn len(&self) -> usize {
        self.list().len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let p = &self.list()[id as usize];
        Cow::Owned(match col {
            0 => return Cow::Borrowed(&p.name),
            1 => p.id.pid.to_string(),
            2 => process_share(&p.cpu),
            3 => bytes(&p.rss),
            4 => io_rate(&p.io, |i| i.read),
            _ => io_rate(&p.io, |i| i.write),
        })
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let list = self.list();
        let io = |p: &Process, f: fn(&Io) -> u64| p.io.value().map(f);
        let mut ids: Vec<u32> = (0..list.len() as u32).collect();
        ids.sort_by(|&a, &b| {
            let (a, b) = (&list[a as usize], &list[b as usize]);
            match col {
                0 if descending => by_name(b, a),
                0 => by_name(a, b),
                1 if descending => b.id.cmp(&a.id),
                1 => a.id.cmp(&b.id),
                2 => known_first(a.cpu.value(), b.cpu.value(), descending),
                3 => known_first(a.rss.value(), b.rss.value(), descending),
                4 => known_first(io(a, |i| i.read), io(b, |i| i.read), descending),
                _ => known_first(io(a, |i| i.write), io(b, |i| i.write), descending),
            }
            .then_with(|| by_name(a, b))
        });
        ids
    }

    fn inspect(&self, id: u32) -> Selection {
        let p = &self.list()[id as usize];
        selection(p)
    }

    /// A Process is the same across readings by its PID and start time.
    fn same(&self, id: u32) -> u64 {
        let p = &self.list()[id as usize];
        (u64::from(p.id.pid) << 40) ^ p.id.start
    }
}

/// What the Inspector shows for `p`, as `ve ui select process` shows it.
pub fn selection(p: &Process) -> Selection {
    Selection {
        kind: "Process",
        id: p.id.pid.to_string(),
        name: p.name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ve_engine::perf::{ProcessId, Reading};

    fn process(pid: u32, name: &str, cpu: Option<f32>) -> Process {
        Process {
            id: ProcessId { pid, start: 1 },
            ppid: 1,
            name: Arc::from(name),
            cpu: cpu.into(),
            rss: Reading::Value(u64::from(pid)),
            cpu_ticks: 0,
            io: Reading::Unsupported,
        }
    }

    #[test]
    fn unknown_cpu_sorts_last_both_ways_and_ties_go_by_name() {
        let rows = ProcessRows {
            table: Some(Arc::new(Processes {
                time: 0,
                boot_time: None,
                ticks_per_second: 100,
                list: vec![
                    process(1, "b", Some(0.1)),
                    process(2, "a", None),
                    process(3, "c", Some(0.5)),
                    process(4, "A", Some(0.1)),
                ],
            })),
        };
        let names = |ids: Vec<u32>| ids.iter().map(|&i| rows.cell(i, 0).into_owned()).collect::<Vec<_>>();
        assert_eq!(names(rows.sorted(CPU, true)), ["c", "A", "b", "a"]);
        assert_eq!(names(rows.sorted(CPU, false)), ["A", "b", "c", "a"]);
        assert_eq!(rows.cell(1, CPU), "—");
        assert_ne!(rows.same(0), rows.same(1));
    }
}
