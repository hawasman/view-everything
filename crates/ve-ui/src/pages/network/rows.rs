//! Network's two tables on the shared table: Traffic per Program (the Span's totals, or the
//! Moment's per second) and the Moment's Connections.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ve_engine::format::size;
use ve_engine::net::{Connection, Connections, Holder, ProgramTraffic};
use ve_engine::ui::Selection;

use super::model::Programs;
use crate::table::{Column, Rows, Sort};

const fn column(title: &'static str, width: Option<f32>, end: bool) -> Column {
    Column {
        title,
        width,
        end,
        bar: false,
    }
}

pub const PROGRAM_COLUMNS: &[Column] = &[
    column("Program", None, false),
    column("Received", Some(120.0), true),
    column("Sent", Some(120.0), true),
    column("Destinations", Some(120.0), true),
    column("New", Some(64.0), false),
];

/// The most received first.
pub const PROGRAM_SORT: Sort = Sort { col: 1, descending: true };

/// The rows: row `id` is `programs.list[id]`.
pub struct ProgramRows(pub Arc<Programs>);

impl ProgramRows {
    fn bytes(&self, b: u64) -> String {
        match self.0.seconds {
            Some(seconds) => format!("{}/s", size(b / u64::from(seconds.max(1)))),
            None => size(b),
        }
    }

    fn is_new(&self, p: &ProgramTraffic) -> bool {
        self.0.new.contains(&p.program)
    }
}

/// What the Inspector shows for Program `p`, as `ve ui select program` shows it.
pub fn selection(p: &ProgramTraffic) -> Selection {
    Selection {
        kind: "Program",
        id: p.program.to_string(),
        name: p.label(),
    }
}

impl Rows for ProgramRows {
    fn len(&self) -> usize {
        self.0.list.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let p = &self.0.list[id as usize];
        Cow::Owned(match col {
            0 => p.label(),
            1 => self.bytes(p.received),
            2 => self.bytes(p.sent),
            3 => p.destinations.len().to_string(),
            _ if self.is_new(p) => "new".to_owned(),
            _ => String::new(),
        })
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let list = &self.0.list;
        let mut ids: Vec<u32> = (0..list.len() as u32).collect();
        ids.sort_by(|&a, &b| {
            let (a, b) = (&list[a as usize], &list[b as usize]);
            let order = match col {
                0 => a.label().to_lowercase().cmp(&b.label().to_lowercase()),
                1 => a.received.cmp(&b.received),
                2 => a.sent.cmp(&b.sent),
                3 => a.destinations.len().cmp(&b.destinations.len()),
                _ => self.is_new(a).cmp(&self.is_new(b)),
            };
            let order = if descending { order.reverse() } else { order };
            order.then_with(|| a.program.cmp(&b.program))
        });
        ids
    }

    fn inspect(&self, id: u32) -> Selection {
        selection(&self.0.list[id as usize])
    }

    /// A Program is the same across readings by its executable.
    fn same(&self, id: u32) -> u64 {
        let mut h = DefaultHasher::new();
        self.0.list[id as usize].program.hash(&mut h);
        h.finish()
    }
}

pub const CONNECTION_COLUMNS: &[Column] = &[
    column("Protocol", Some(80.0), false),
    column("Local", Some(220.0), false),
    column("Remote", None, false),
    column("State", Some(110.0), false),
    column("Process", Some(200.0), false),
];

/// The rows: row `id` is `list[id]`, open conversations first as the Engine orders them.
pub struct ConnectionRows(pub Arc<Connections>);

/// What a Connection's Process cell says.
pub fn holder_text(holder: &Holder) -> String {
    match holder {
        Holder::Process { id, name } => format!("{name} · {}", id.pid),
        Holder::Unknown => "unknown".to_owned(),
        Holder::Nobody => "none, closed".to_owned(),
    }
}

fn remote(c: &Connection) -> String {
    if c.has_remote() { c.remote.to_string() } else { "none".to_owned() }
}

impl Rows for ConnectionRows {
    fn len(&self) -> usize {
        self.0.list.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let c = &self.0.list[id as usize];
        match col {
            0 => Cow::Borrowed(c.protocol.label()),
            1 => Cow::Owned(c.local.to_string()),
            2 => Cow::Owned(remote(c)),
            3 => Cow::Borrowed(c.state.label(c.protocol)),
            _ => Cow::Owned(holder_text(&c.holder)),
        }
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let list = &self.0.list;
        let mut ids: Vec<u32> = (0..list.len() as u32).collect();
        // The Engine's order (open conversations first) breaks ties.
        ids.sort_by(|&a, &b| {
            let (x, y) = (&list[a as usize], &list[b as usize]);
            let order = match col {
                0 => x.protocol.cmp(&y.protocol),
                1 => x.local.cmp(&y.local),
                2 => x.remote.cmp(&y.remote),
                3 => x.state.label(x.protocol).cmp(y.state.label(y.protocol)),
                _ => holder_text(&x.holder).to_lowercase().cmp(&holder_text(&y.holder).to_lowercase()),
            };
            let order = if descending { order.reverse() } else { order };
            if order == Ordering::Equal { a.cmp(&b) } else { order }
        });
        ids
    }

    /// A Connection held by a known Process shows that Process, as rc.1 did.
    fn inspect(&self, id: u32) -> Selection {
        let c = &self.0.list[id as usize];
        match &c.holder {
            Holder::Process { id, name } => Selection {
                kind: "Process",
                id: id.pid.to_string(),
                name: name.to_string(),
            },
            Holder::Unknown | Holder::Nobody => Selection {
                kind: "Connection",
                id: format!("{} {} → {}", c.protocol.label(), c.local, remote(c)),
                name: String::new(),
            },
        }
    }

    /// A Connection is the same across readings by its protocol and addresses.
    fn same(&self, id: u32) -> u64 {
        let c = &self.0.list[id as usize];
        let mut h = DefaultHasher::new();
        (c.protocol, c.local, c.remote).hash(&mut h);
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use ve_engine::net::Bytes;

    fn program(path: &str, received: u64, sent: u64) -> ProgramTraffic {
        ProgramTraffic {
            program: path.into(),
            owner: None,
            received,
            sent,
            destinations: Vec::new(),
        }
    }

    #[test]
    fn a_span_lists_bytes_a_moment_lists_rates_and_new_programs_say_so() {
        let programs = Programs {
            list: vec![program("/usr/bin/steam", 3 << 30, 1 << 20), program("/usr/bin/rsync", 0, 5 << 20)],
            seconds: None,
            other: Bytes::default(),
            new: HashSet::from([Arc::from("/usr/bin/rsync")]),
        };
        let rows = ProgramRows(Arc::new(programs.clone()));
        assert_eq!(rows.cell(0, 1), size(3 << 30));
        assert_eq!((rows.cell(0, 4), rows.cell(1, 4)), ("".into(), "new".into()));
        let names = |ids: Vec<u32>| ids.iter().map(|&i| rows.cell(i, 0).into_owned()).collect::<Vec<_>>();
        assert_eq!(names(rows.sorted(2, true)), ["/usr/bin/rsync", "/usr/bin/steam"]);
        assert_eq!(names(rows.sorted(1, true)), ["/usr/bin/steam", "/usr/bin/rsync"]);
        let rates = ProgramRows(Arc::new(Programs {
            seconds: Some(2),
            ..programs
        }));
        assert_eq!(rates.cell(1, 2), format!("{}/s", size(5 << 19)));
        assert_eq!(rows.inspect(0).kind, "Program");
        assert_ne!(rows.same(0), rows.same(1));
    }
}
