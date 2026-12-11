//! What Network shows, read off the UI thread ([`read`]): the graph over the Timeline dock's
//! range with its marks, Traffic per Program for the Span (or the Moment), the interfaces and
//! Connections at the Moment, and the Program the Inspector shows. Reading the per-minute
//! rollups and the Programs' Owners can wait on the disk and the Index, so nothing here runs
//! in a frame.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;

use ve_engine::Engine;
use ve_engine::net::{Bytes, NetSample, New, ProgramTraffic, Spike, Summary};
use ve_engine::perf::SPAN;
use ve_engine::timeline::Moment;
use ve_engine::ui::Span;

/// The stretch the graph and the Timeline dock's Network lane show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    #[default]
    Hour,
    Day,
    Month,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Hour, Range::Day, Range::Month];

    pub fn label(self) -> &'static str {
        match self {
            Range::Hour => "1 h",
            Range::Day => "24 h",
            Range::Month => "30 d",
        }
    }

    pub fn seconds(self) -> i64 {
        match self {
            Range::Hour => SPAN,
            Range::Day => 86_400,
            Range::Month => 30 * 86_400,
        }
    }

    /// Its place in [`Range::ALL`], as the dock's control orders them.
    pub fn index(self) -> usize {
        Range::ALL.iter().position(|&r| r == self).unwrap_or(0)
    }
}

/// Slices the page's graph is cut into, and the Inspector's.
pub const SLICES: usize = 360;
pub const PROGRAM_SLICES: usize = 90;

/// What a reading is for: a new one is read once any of it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub range: Range,
    pub span: Option<Span>,
    pub moment: Moment,
    /// The Program the Inspector shows.
    pub program: Option<String>,
    /// The newest second the reading covers.
    pub now: i64,
}

/// Traffic per Program, as the table lists it.
#[derive(Clone, Debug, Default)]
pub struct Programs {
    /// The most first.
    pub list: Vec<ProgramTraffic>,
    /// Over how many seconds a Moment's table was counted (its rows are per second); `None`
    /// for a Span's totals.
    pub seconds: Option<u32>,
    /// What the per-minute rollups summed beyond the Programs they keep (a Span only).
    pub other: Bytes,
    /// The Programs first seen in the Span (or the range shown).
    pub new: HashSet<Arc<str>>,
}

/// One Destination of the Program the Inspector shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub address: IpAddr,
    /// The name the Program asked DNS for, else the address's reverse-DNS name, once found.
    pub name: Option<Arc<str>>,
    pub received: u64,
    pub sent: u64,
    /// First reached in the Span (or the range shown).
    pub new: bool,
}

/// The Program the Inspector shows: its own graph over the range and its Destinations.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub program: String,
    pub graph: Vec<Option<Bytes>>,
    pub destinations: Vec<Destination>,
    /// First seen in the Span (or the range shown).
    pub new: bool,
}

/// One reading of Network.
#[derive(Clone, Debug, Default)]
pub struct View {
    /// The range's first and last second.
    pub from: i64,
    pub to: i64,
    pub graph: Vec<Option<Bytes>>,
    pub spikes: Vec<Spike>,
    pub new: Vec<New>,
    pub programs: Arc<Programs>,
    /// The Moment's sample: interfaces and Connections, and Traffic's scope.
    pub sample: Option<NetSample>,
    /// What each interface moved over the last hour.
    pub hour: Option<Summary>,
    pub program: Option<Program>,
    /// The Traffic helper counts now: Traffic is complete.
    pub complete: bool,
}

/// The stretch whose new marks count: the Span when there is one, else the range shown.
fn marks_stretch(ask: &Ask, from: i64) -> (i64, i64) {
    ask.span.map_or((from, ask.now), |s| (s.from, s.to))
}

/// Reads Network for `ask` from the Engine. Reads the rollups on disk and asks the Index for
/// Owners: never call it on the UI thread.
pub fn read(engine: &Engine, ask: Ask) -> View {
    let net = &engine.net;
    let to = ask.now;
    let from = to - ask.range.seconds() + 1;
    let graph = net.graph(from, to, SLICES);
    let spikes = net.spikes(from, to);
    let new = net.new_marks(from, to);
    let sample = net.at(ask.moment);
    let (mark_from, mark_to) = marks_stretch(&ask, from);
    let new_in: Vec<&New> = new.iter().filter(|n| (mark_from..=mark_to).contains(&n.time)).collect();
    let mut programs = match ask.span {
        Some(span) => {
            let traffic = net.traffic(span.from, span.to).unwrap_or_default();
            Programs {
                list: traffic.programs,
                seconds: None,
                other: traffic.other,
                new: HashSet::new(),
            }
        }
        None => match sample.as_ref().and_then(|x| x.traffic.value().cloned()) {
            Some(t) => Programs {
                list: net.programs(&t),
                seconds: Some(t.seconds.max(1)),
                other: Bytes::default(),
                new: HashSet::new(),
            },
            None => Programs::default(),
        },
    };
    programs.new = new_in
        .iter()
        .filter(|n| n.destination.is_none())
        .map(|n| n.program.clone())
        .collect();
    let program = ask.program.as_deref().map(|path| {
        let found = programs.list.iter().find(|p| &*p.program == path);
        // A Destination's name as it was asked for at the Span's start, or now.
        let name = |address: IpAddr| match ask.span {
            Some(span) => net.destination_name_at(address, span.from),
            None => net.destination_name(address),
        };
        let new_destination = |address: IpAddr| new_in.iter().any(|n| &*n.program == path && n.destination == Some(address));
        Program {
            program: path.to_owned(),
            graph: net.program_graph(path, from, to, PROGRAM_SLICES),
            destinations: found.map_or_else(Vec::new, |p| {
                p.destinations
                    .iter()
                    .map(|d| Destination {
                        address: d.address,
                        name: name(d.address),
                        received: d.received,
                        sent: d.sent,
                        new: new_destination(d.address),
                    })
                    .collect()
            }),
            new: programs.new.iter().any(|p| &**p == path),
        }
    });
    View {
        from,
        to,
        graph,
        spikes,
        new,
        programs: Arc::new(programs),
        hour: Some(net.summary(to - SPAN + 1, to)),
        program,
        complete: engine.net_helper_counting() || sample.as_ref().and_then(|x| x.traffic.value()).is_some_and(|t| t.complete),
        sample,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_count_in_the_span_else_the_range() {
        let ask = Ask {
            range: Range::Day,
            span: None,
            moment: Moment::Live,
            program: None,
            now: 1_000,
        };
        assert_eq!(marks_stretch(&ask, 10), (10, 1_000));
        let ask = Ask {
            span: Some(Span { from: 400, to: 500 }),
            ..ask
        };
        assert_eq!(marks_stretch(&ask, 10), (400, 500));
    }

    #[test]
    fn ranges_read_as_the_dock_names_them() {
        let labels: Vec<&str> = Range::ALL.iter().map(|r| r.label()).collect();
        assert_eq!(labels, ["1 h", "24 h", "30 d"]);
        assert_eq!(Range::Day.seconds(), 86_400);
        assert_eq!(Range::Month.index(), 2);
    }
}
