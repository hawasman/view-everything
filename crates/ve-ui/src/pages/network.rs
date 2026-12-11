//! Network (#132): the up/down graph over the Timeline dock's range (1 h, 24 h, 30 d) with its
//! spike and new marks, then Traffic per Program for the Span (or the Moment, or Live) on the
//! shared table, and the interfaces and Connections as tabs, at parity with rc.1. Dragging across
//! the graph or the dock's Network lane sets the Span; a click on a spike mark sets it to that
//! spike; Back to Live clears it. A Program selected opens the Inspector with its own graph and
//! its Destinations. The scope line says what Traffic leaves out until the administrator
//! Permission is on; its one button explains, then starts `ve-nettrace` (nothing asks when the
//! page opens).
//!
//! What it shows is read off the UI thread ([`model::read`]): the rollups on disk and the
//! Programs' Owners can wait.

use std::sync::Arc;

use chrono::{Local, TimeZone};
use rune::{Cx, El, ScrollSpec, Shape, Tx, canvas_with, col, el, row, text};
use ve_engine::format::size;
use ve_engine::net::helper::TCP_ONLY;
use ve_engine::net::{Bytes, Interface, InterfaceSummary};
use ve_engine::perf::Reading;
use ve_engine::permissions::Kind;
use ve_engine::timeline::Moment;
use ve_engine::ui::{Page, Selection};

use super::{PageDef, RailGroup};
use crate::actions;
use crate::controls::{self, segmented};
use crate::state::State;
use crate::table::{self, Table};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind as Button, caption};

mod graph;
mod model;
mod rows;

pub use graph::lane;
use model::{Ask, Range, View};
use rows::{CONNECTION_COLUMNS, ConnectionRows, PROGRAM_COLUMNS, PROGRAM_SORT, ProgramRows};

pub const PAGE: PageDef = PageDef {
    page: Page::Network,
    title: "Network",
    rail: None,
    group: Some(RailGroup::Performance),
    has_query: false,
    foot: false,
    shown: |s| s.reading.has_network,
    view,
    lane: Some(lane),
    facts: Some(facts),
    inspector: Some(inspector),
};

/// The tables' keys.
const PROGRAMS: &str = "network/programs";
const CONNECTIONS: &str = "network/connections";
/// The tables' height: about eight rows, the page scrolling around them.
const TABLE_H: f32 = 420.0;
/// The page's graph, and the Inspector's.
const GRAPH_H: f32 = 160.0;
const PROGRAM_GRAPH_H: f32 = 56.0;
/// Spikes listed under the graph at most, the newest.
const SPIKES_LISTED: usize = 4;
/// What a reading with no reader on this platform, and one unknown this second, say.
const UNSUPPORTED: &str = "unsupported";
const UNKNOWN: &str = "—";
/// The Complete Traffic dialog's title.
const COMPLETE: &str = "Complete Traffic";

/// The tabs under the graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Programs,
    Interfaces,
    Connections,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Programs, Tab::Interfaces, Tab::Connections];

    fn label(self) -> &'static str {
        match self {
            Tab::Programs => "Programs",
            Tab::Interfaces => "Interfaces",
            Tab::Connections => "Connections",
        }
    }
}

/// The page's state: the dock's range, the reading shown, the tables and the dialog.
#[derive(Default)]
pub struct NetworkState {
    /// The Timeline dock's range on Network.
    pub range: Range,
    pub tab: Tab,
    pub view: Arc<View>,
    pub programs: Option<Table>,
    pub connections: Option<Table>,
    /// What the reading on its way, or the last one, was asked for.
    asked: Option<Ask>,
    busy: bool,
    /// The Complete Traffic dialog is open.
    pub explain: bool,
    /// What starting the Traffic helper said.
    pub note: Option<String>,
}

impl NetworkState {
    /// Shows `view`; the tables keep their sort and selection.
    pub fn show(&mut self, view: View) {
        if !Arc::ptr_eq(&self.view.programs, &view.programs) {
            let rows = Arc::new(ProgramRows(view.programs.clone()));
            match &mut self.programs {
                Some(t) => t.set_rows(rows),
                None => {
                    let mut t = Table::new(PROGRAMS, PROGRAM_COLUMNS, rows);
                    t.sort_by(PROGRAM_SORT);
                    self.programs = Some(t);
                }
            }
        }
        let connections = view.sample.as_ref().and_then(|x| x.connections.value().cloned());
        let shown = self.view.sample.as_ref().and_then(|x| x.connections.value().cloned());
        let same = match (&connections, &shown) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if !same || self.connections.is_none() {
            let rows = Arc::new(ConnectionRows(connections.unwrap_or_default()));
            match &mut self.connections {
                Some(t) => t.set_rows(rows),
                None => self.connections = Some(Table::new(CONNECTIONS, CONNECTION_COLUMNS, rows)),
            }
        }
        self.view = Arc::new(view);
    }

    /// The dialog `ve ui status` lists, if one is open.
    pub fn open_dialog(&self) -> Option<&'static str> {
        self.explain.then_some(COMPLETE)
    }
}

/// The Program the Inspector shows, by its executable's path.
fn inspected_program(s: &State) -> Option<&str> {
    s.selection.as_ref().filter(|x| x.kind == "Program").map(|x| x.id.as_str())
}

/// `AppSpec::poll` (through `hooks`): while the page shows, asks for a new reading off the UI
/// thread once the range, Span, Moment or Inspector changed, or time moved on (every two
/// seconds Live, every ten otherwise, so Destination names found since fill in).
pub fn poll(s: &mut State) -> bool {
    let Some(engine) = s.engine.clone() else {
        return false;
    };
    if s.page != Page::Network || s.network.busy {
        return false;
    }
    let live = s.moment == Moment::Live && s.span.is_none();
    let now = s.reading.now;
    let ask = Ask {
        range: s.network.range,
        span: s.span,
        moment: s.moment,
        program: inspected_program(s).map(str::to_owned),
        now: now - now.rem_euclid(if live { 2 } else { 10 }),
    };
    if s.network.asked.as_ref() == Some(&ask) {
        return false;
    }
    s.network.busy = true;
    s.network.asked = Some(ask.clone());
    actions::later(
        "network reading",
        move || model::read(&engine, ask),
        |s: &mut State, view| {
            s.network.busy = false;
            s.network.show(view);
        },
    );
    false
}

/// A time as the page says it: the clock today, the date and clock before.
fn when(t: i64, now: i64) -> String {
    match Local.timestamp_opt(t, 0).earliest() {
        Some(at) if (now - t).abs() < 86_400 => at.format("%H:%M:%S").to_string(),
        Some(at) => at.format("%Y-%m-%d %H:%M").to_string(),
        None => UNKNOWN.to_owned(),
    }
}

/// A Span as the page says it.
pub fn span_label(from: i64, to: i64, now: i64) -> String {
    format!("{} – {}", when(from, now), when(to, now))
}

/// Bytes received and sent, as one line.
fn both(received: u64, sent: u64) -> String {
    format!("↓ {} · ↑ {}", size(received), size(sent))
}

/// The Inspector's facts for what the page put there: a Program's Traffic in the Span (or at the
/// Moment), or a Process holding Connections.
fn facts(s: &State) -> Vec<(String, String)> {
    let Some(sel) = &s.selection else { return Vec::new() };
    let v = &s.network.view;
    match sel.kind {
        "Program" => {
            let Some(p) = v.programs.list.iter().find(|p| *p.program == *sel.id) else {
                return vec![("Traffic".into(), "None in the Span or at the Moment".into())];
            };
            let (received, sent) = match v.programs.seconds {
                Some(seconds) => (
                    format!("{}/s", size(p.received / u64::from(seconds))),
                    format!("{}/s", size(p.sent / u64::from(seconds))),
                ),
                None => (size(p.received), size(p.sent)),
            };
            let over = match s.span {
                Some(span) => format!("The Span, {}", span_label(span.from, span.to, s.reading.now)),
                None => "Per second at the Moment".to_owned(),
            };
            let mut facts = vec![
                ("Over".to_owned(), over),
                ("Received".to_owned(), received),
                ("Sent".to_owned(), sent),
                ("Destinations".to_owned(), p.destinations.len().to_string()),
            ];
            if let Some(owner) = &p.owner {
                facts.insert(0, ("Owner".to_owned(), owner.to_string()));
            }
            facts
        }
        "Process" => {
            let held = v.sample.as_ref().and_then(|x| x.connections.value()).map_or(0, |c| {
                c.list
                    .iter()
                    .filter(|c| matches!(&c.holder, ve_engine::net::Holder::Process { id, .. } if id.pid.to_string() == sel.id))
                    .count()
            });
            vec![
                ("PID".to_owned(), sel.id.clone()),
                ("Connections at the Moment".to_owned(), held.to_string()),
            ]
        }
        _ => Vec::new(),
    }
}

/// A small graph of `slices`: received up, sent down.
fn small_graph(key: &str, slices: &[Option<Bytes>], p: &Palette) -> El {
    let slices: Arc<Vec<Option<Bytes>>> = Arc::new(slices.to_vec());
    let (up, down, base) = (p.accent, p.accent.alpha(0.5), p.border);
    canvas_with(move |[w, h], _| {
        let n = slices.len().max(1);
        let column = w / n as f32;
        let mid = (h / 2.0).round();
        let top = slices.iter().flatten().map(|b| b.received.max(b.sent)).max().unwrap_or(0).max(1);
        let mut shape = Shape::with_capacity(2 * n + 1).rect([0.0, mid, w, 1.0], base);
        for (i, b) in slices.iter().enumerate() {
            let Some(b) = b else { continue };
            let x = i as f32 * column;
            let (r, s) = (graph::bar(b.received, top, mid - 2.0), graph::bar(b.sent, top, mid - 2.0));
            shape = shape
                .rect([x, mid - r, column.max(1.0), r], up)
                .rect([x, mid + 1.0, column.max(1.0), s], down);
        }
        shape
    })
    .key(key)
    .role("img")
    .label("The Program's Traffic over the range: received up, sent down")
    .w_full()
    .h(PROGRAM_GRAPH_H)
}

/// Under the Inspector's facts for a Program: its own graph over the range and its Destinations,
/// each named where a name is known, with its bytes and whether it is new.
fn inspector(s: &State, p: &Palette) -> Option<El> {
    let path = inspected_program(s)?;
    let v = &s.network.view;
    let program = v.program.as_ref().filter(|x| x.program == path);
    let mut body = col().key("inspector/network").w_full().gap(theme::GAP);
    let Some(program) = program else {
        return Some(body.child(caption("Reading…", p)));
    };
    if program.new {
        body = body.child(widgets::tag("inspector/network/new", "new Program", p));
    }
    body = body
        .child(caption(&format!("Traffic over the last {}", s.network.range.label()), p))
        .child(small_graph("inspector/network/graph", &program.graph, p));
    let heading = format!("Destinations ({})", program.destinations.len());
    body = body.child(text(heading).font(theme::BODY_STRONG).color(p.text));
    if program.destinations.is_empty() {
        return Some(body.child(caption("None in the Span or at the Moment.", p).wrap()));
    }
    for (i, d) in program.destinations.iter().enumerate() {
        let address = d.address.to_string();
        let title = d.name.as_deref().unwrap_or(&address);
        let mut line = row()
            .w_full()
            .gap(theme::INNER)
            .center_y()
            .child(text(title).font(theme::BODY).color(p.text).truncate().grow(1.0).min_w(0.0));
        if d.new {
            line = line.child(widgets::tag(&format!("inspector/network/d{i}/new"), "new", p));
        }
        let mut item = col().key(format!("inspector/network/d{i}")).w_full().gap(theme::TIGHT).child(line);
        if d.name.is_some() {
            item = item.child(caption(&address, p));
        }
        let bytes = match v.programs.seconds {
            Some(seconds) => format!(
                "↓ {}/s · ↑ {}/s",
                size(d.received / u64::from(seconds)),
                size(d.sent / u64::from(seconds))
            ),
            None => both(d.received, d.sent),
        };
        body = body.child(item.child(caption(&bytes, p)));
    }
    Some(body)
}

fn card(key: &str, p: &Palette) -> El {
    col()
        .key(key)
        .w_full()
        .padding(theme::CARD_PAD)
        .gap(theme::GAP)
        .radius(theme::RADIUS_CARD)
        .fill(p.surface)
        .border(1.0, p.border)
}

fn section(words: &str, p: &Palette) -> El {
    text(words).font(theme::SECTION).color(p.text)
}

fn view(s: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    let me = &s.network;
    let v = &me.view;
    let now = s.reading.now;
    let facts = match (s.span, s.moment, &v.sample) {
        (Some(span), _, _) => format!("Span {}", span_label(span.from, span.to, now)),
        (None, Moment::Live, Some(x)) => format!("Live · sampled at {}", when(x.time, now)),
        (None, Moment::Live, None) => "Live · no sample yet".to_owned(),
        (None, Moment::At(t), _) => format!("At {}", when(t, now)),
    };
    let head = col()
        .key("network/head")
        .w_full()
        .gap(theme::TIGHT)
        .child(widgets::page_title(PAGE.title, p))
        .child(caption(&facts, p).key("network/facts"));
    let tabs = segmented(
        "network/tabs",
        &Tab::ALL.map(Tab::label),
        Tab::ALL.iter().position(|&t| t == me.tab).unwrap_or(0),
        p,
        |s: &mut State, i, _: &mut Tx| s.network.tab = Tab::ALL[i],
    );
    let body = match me.tab {
        Tab::Programs => programs_panel(s, p),
        Tab::Interfaces => interfaces_panel(s, p),
        Tab::Connections => connections_panel(s, p),
    };
    let page = col()
        .key("page/network")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .gap(theme::GAP)
        .child(head)
        .child(graph_panel(s, p))
        .child(tabs)
        .child(body);
    let root = col().key("network/root").w_full().grow(1.0).min_h(0.0).child(page);
    // The dialog goes at the page's root: inside the scroll area it would be clipped.
    if me.explain {
        return root.child(explain(cx.window_size(), p));
    }
    root
}

/// The graph, its scope line and the newest spikes.
fn graph_panel(s: &State, p: &Palette) -> El {
    let me = &s.network;
    let v = &me.view;
    let complete = v.complete;
    let mut head = row()
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(section("Traffic", p))
        .child(caption(&format!("Received up, sent down · last {}", me.range.label()), p))
        .child(el().grow(1.0));
    if complete {
        head = head.child(caption("Every protocol, every user's Processes", p).key("network/scope"));
    } else {
        head = head.child(caption(TCP_ONLY, p).key("network/scope")).child(widgets::button(
            "network/complete",
            "Complete Traffic…",
            Button::Secondary,
            false,
            p,
            |s: &mut State, _: &mut Tx| s.network.explain = true,
        ));
    }
    let mut panel = card("network/graph-panel", p)
        .child(head)
        .child(graph::view("network/graph", s, GRAPH_H, p));
    if let Some(note) = &me.note {
        panel = panel.child(caption(note, p).key("network/note").wrap());
    }
    let mut marks = row().key("network/spikes").w_full().gap(theme::INNER).center_y();
    if v.spikes.is_empty() {
        marks = marks.child(caption(
            "No spikes in this range. Drag across the graph or the Timeline dock to choose a Span.",
            p,
        ));
    } else {
        marks = marks.child(caption("Spikes:", p));
        let newest = v.spikes.len().saturating_sub(SPIKES_LISTED);
        for (i, spike) in v.spikes.iter().enumerate().skip(newest) {
            let who = spike.top.as_ref().map_or(String::new(), |t| format!(" · {}", t.name()));
            let label = format!("{} · {}{who}", when(spike.from, s.reading.now), size(spike.moved.moved()));
            let span = ve_engine::ui::Span {
                from: spike.from,
                to: spike.to,
            };
            let on = s.span == Some(span);
            marks = marks.child(widgets::button(
                &format!("network/spike/{i}"),
                &label,
                if on { Button::Secondary } else { Button::Ghost },
                false,
                p,
                move |s: &mut State, _: &mut Tx| graph::set_span(s, Some(span)),
            ));
        }
    }
    panel.child(marks)
}

/// Traffic per Program for the Span, or at the Moment.
fn programs_panel(s: &State, p: &Palette) -> El {
    let v = &s.network.view;
    let n = v.programs.list.len();
    let note = match (s.span, v.programs.seconds) {
        (Some(span), _) => {
            let mut note = format!("{n} in the Span {}", span_label(span.from, span.to, s.reading.now));
            if v.programs.other.moved() > 0 {
                note.push_str(&format!(" · {} by Programs too small to keep", size(v.programs.other.moved())));
            }
            note
        }
        (None, Some(_)) if s.moment == Moment::Live => format!("{n} moving bytes, per second"),
        (None, Some(_)) => format!("{n} at the Moment, per second"),
        (None, None) => "No Traffic was read at the Moment".to_owned(),
    };
    let head = row()
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(section("Traffic per Program", p))
        .child(el().grow(1.0))
        .child(caption(&note, p).key("network/programs/note"));
    card("network/programs-panel", p)
        .child(head)
        .child(
            col()
                .w_full()
                .h(TABLE_H)
                .child(table::view(s, |s| s.network.programs.as_ref(), |s| s.network.programs.as_mut(), p)),
        )
}

/// A rate as the page says it; "—" while unknown.
fn rate(reading: &Reading<u64>) -> String {
    reading.value().map_or_else(|| UNKNOWN.to_owned(), |&v| format!("{}/s", size(v)))
}

/// Bytes moved, "—" while unknown.
fn moved(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| UNKNOWN.to_owned(), size)
}

/// A rate summed over every interface; unknown if any interface's is.
fn total(interfaces: &[Interface], rate: impl Fn(&Interface) -> Reading<u64>) -> Reading<u64> {
    interfaces.iter().try_fold(0, |sum, i| rate(i).value().map(|v| sum + v)).into()
}

/// A fixed-width cell with its text at the end.
fn end(width: f32, words: &str, ink: rune::Color) -> El {
    row()
        .w(width)
        .justify_end()
        .child(text(words).font(theme::BODY).color(ink).nowrap())
}

/// Width of each number column of the interfaces table.
const NUMBER_W: f32 = 130.0;

/// The Moment's throughput and the hour's totals, then one row per interface at the Moment and
/// those seen in the last hour but not then, as rc.1 listed them.
fn interfaces_panel(s: &State, p: &Palette) -> El {
    let v = &s.network.view;
    let interfaces = v.sample.as_ref().map(|x| &x.interfaces);
    let no_hour = ve_engine::net::Summary {
        seconds: 0,
        interfaces: Vec::new(),
        connections: None,
        traffic: None,
    };
    let hour = v.hour.as_ref().unwrap_or(&no_hour);
    let (receiving, sending) = match interfaces {
        Some(Reading::Value(i)) => (rate(&total(i, Interface::receive_rate)), rate(&total(i, Interface::send_rate))),
        Some(Reading::Unsupported) => (UNSUPPORTED.to_owned(), UNSUPPORTED.to_owned()),
        None => (UNKNOWN.to_owned(), UNKNOWN.to_owned()),
    };
    let received = hour.interfaces.iter().filter_map(|i| i.received).reduce(|a, b| a + b);
    let sent = hour.interfaces.iter().filter_map(|i| i.sent).reduce(|a, b| a + b);
    let busiest = hour.busiest().map_or(String::new(), |i| format!("most on {}", i.name));
    let mut kpis = row().key("network/kpis").w_full().gap(theme::GAP);
    for (label, figure, note) in [
        ("Receiving", receiving, String::new()),
        ("Sending", sending, String::new()),
        ("Received, last hour", moved(received), busiest),
        ("Sent, last hour", moved(sent), String::new()),
    ] {
        kpis = kpis.child(
            card(&format!("network/kpi/{label}"), p)
                .grow(1.0)
                .min_w(0.0)
                .gap(theme::TIGHT)
                .child(caption(label, p))
                .child(text(figure.as_str()).font(theme::KPI).color(p.text).nowrap())
                .child(caption(&note, p).truncate()),
        );
    }
    let panel = card("network/interfaces", p).child(section("Interfaces", p));
    let list = match interfaces {
        None => caption("No sample at the Moment.", p),
        Some(Reading::Unsupported) => caption(UNSUPPORTED, p),
        Some(Reading::Value(there)) if there.is_empty() && hour.interfaces.is_empty() => caption("No interfaces besides loopback", p),
        Some(Reading::Value(there)) => {
            let of = |name: &str| hour.interfaces.iter().find(|h| &*h.name == name);
            let line = |name: &str, note: Option<String>, receive: Reading<u64>, send: Reading<u64>, total: Option<&InterfaceSummary>| {
                let (r, t) = total.map_or((None, None), |m| (m.received, m.sent));
                let ink = |known: bool| if known { p.text } else { p.muted };
                let mut label = row()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(theme::INNER)
                    .child(text(name).font(theme::BODY).color(p.text).truncate());
                if let Some(note) = note {
                    label = label.child(caption(&note, p));
                }
                row()
                    .key(format!("network/interface/{name}"))
                    .w_full()
                    .h(32.0)
                    .center_y()
                    .border_sides([1.0, 0.0, 0.0, 0.0], p.rule)
                    .child(label)
                    .child(end(NUMBER_W, &rate(&receive), ink(receive.value().is_some())))
                    .child(end(NUMBER_W, &rate(&send), ink(send.value().is_some())))
                    .child(end(NUMBER_W, &moved(r), ink(r.is_some())))
                    .child(end(NUMBER_W, &moved(t), ink(t.is_some())))
            };
            let mut header = row()
                .w_full()
                .h(24.0)
                .center_y()
                .child(text("Interface").font(theme::SMALL).color(p.muted).grow(1.0));
            for title in ["Receive", "Send", "Received, hour", "Sent, hour"] {
                header = header.child(row().w(NUMBER_W).justify_end().child(text(title).font(theme::SMALL).color(p.muted)));
            }
            // Busiest over the hour first; the kernel's order after that.
            let mut order: Vec<&Interface> = there.iter().collect();
            order.sort_by_key(|i| std::cmp::Reverse(of(&i.name).map_or(0, InterfaceSummary::moved)));
            let missing = match s.moment {
                Moment::Live => "gone",
                Moment::At(_) => "not there at this Moment",
            };
            let mut list = col().w_full().child(header);
            for i in order {
                list = list.child(line(&i.name, None, i.receive_rate(), i.send_rate(), of(&i.name)));
            }
            for h in hour.interfaces.iter().filter(|h| !there.iter().any(|i| i.name == h.name)) {
                let note = format!("{missing} · last seen {}", when(h.last_seen, s.reading.now));
                list = list.child(line(&h.name, Some(note), Reading::Unsupported, Reading::Unsupported, Some(h)));
            }
            list
        }
    };
    col().w_full().gap(theme::GAP).child(kpis).child(panel.child(list))
}

/// Every Connection at the Moment (all of them Live, the kept top of a past second), open
/// conversations first; one held by a known Process shows that Process in the Inspector.
fn connections_panel(s: &State, p: &Palette) -> El {
    let v = &s.network.view;
    let connections = v.sample.as_ref().map(|x| &x.connections);
    let note = match connections {
        Some(Reading::Value(c)) => match s.moment {
            Moment::At(_) if c.list.len() >= ve_engine::net::RETAINED => {
                format!("{} kept of that second, open conversations first", c.list.len())
            }
            Moment::At(_) => format!("{} then", c.list.len()),
            Moment::Live => format!("{} open", c.list.len()),
        },
        _ => String::new(),
    };
    let head = row()
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(section("Connections", p))
        .child(el().grow(1.0))
        .child(caption(&note, p).key("network/connections/note"));
    let panel = card("network/connections-panel", p).child(head);
    match connections {
        None => panel.child(caption("No sample at the Moment.", p)),
        Some(Reading::Unsupported) => panel.child(caption(UNSUPPORTED, p)),
        Some(Reading::Value(c)) if c.list.is_empty() => panel.child(caption("No open Connections", p)),
        Some(Reading::Value(_)) => panel.child(col().w_full().h(TABLE_H).child(table::view(
            s,
            |s| s.network.connections.as_ref(),
            |s| s.network.connections.as_mut(),
            p,
        ))),
    }
}

/// The Complete Traffic dialog: what the helper is and what it asks, before it asks.
fn explain(window: (f32, f32), p: &Palette) -> El {
    let words = [
        format!(
            "Without it, Traffic is {TCP_ONLY}: the kernel tells anyone each TCP connection's bytes, but only your own Processes can be matched to them."
        ),
        "The ve-nettrace helper counts every protocol and every user's Processes. It runs as the administrator: your system asks for your password once, now. It runs only while View Everything runs.".to_owned(),
        "Starting it grants the Traffic helper Permission. Revoke it in Settings › Permissions to stop the helper.".to_owned(),
    ];
    let mut body = col().w_full().gap(theme::INNER);
    for (i, w) in words.iter().enumerate() {
        body = body.child(
            text(w.as_str())
                .key(format!("network/complete/words/{i}"))
                .w_full()
                .wrap()
                .font(theme::BODY)
                .color(p.text),
        );
    }
    let footer = row()
        .w_full()
        .gap(theme::INNER)
        .child(el().grow(1.0))
        .child(widgets::button(
            "network/complete/cancel",
            "Cancel",
            Button::Secondary,
            false,
            p,
            |s: &mut State, _: &mut Tx| s.network.explain = false,
        ))
        .child(widgets::button(
            "network/complete/start",
            "Start the helper",
            Button::Primary,
            false,
            p,
            |s: &mut State, _: &mut Tx| start_helper(s),
        ));
    controls::dialog("network/complete", COMPLETE, body, footer, window, p, |s: &mut State| {
        s.network.explain = false
    })
}

/// Grants the Traffic helper Permission and starts `ve-nettrace` off the UI thread: the
/// authentication prompt is the system's. What keeps it from running shows in the status strip.
fn start_helper(s: &mut State) {
    s.network.explain = false;
    let Some(engine) = s.engine.clone() else { return };
    s.network.note = Some("Starting the Traffic helper: your system asks for the administrator password.".to_owned());
    actions::later(
        "the Traffic helper",
        move || {
            engine.permissions().grant(Kind::NetTrace, chrono::Utc::now().timestamp())?;
            engine.set_net_helper(true);
            Ok(engine.permissions().list())
        },
        |s: &mut State, granted: Result<Vec<ve_engine::permissions::Permission>, String>| match granted {
            Ok(list) => {
                s.reading.settings.permissions = list.clone();
                if let Err(e) = s.settings.settings.save(|| list) {
                    s.network.note = Some(format!("Could not save settings: {e}"));
                }
            }
            Err(e) => s.network.note = Some(e),
        },
    );
}

/// What `ve ui select program` shows: the Program in the Inspector, named by its executable.
pub fn select_program(path: &str) -> Selection {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    Selection {
        kind: "Program",
        id: path.to_owned(),
        name: name.to_owned(),
    }
}

/// The `network` scene: a day with a spike, the Span on it, its top Program in the Inspector.
pub fn scene(s: &mut State) {
    use std::collections::HashSet;
    use ve_engine::net::{
        Connection, Connections, DestinationTraffic, Holder, NetSample, New, ProgramTraffic, Protocol, Spike, State as Tcp, Summary,
    };
    use ve_engine::perf::ProcessId;
    let now = s.reading.now;
    s.reading.has_network = true;
    s.network.range = Range::Day;
    let mb = 1024 * 1024;
    let (from, to) = (now - 86_400 + 1, now);
    let spike_at = now - 3 * 3600;
    let graph: Vec<Option<Bytes>> = (0..model::SLICES)
        .map(|i| {
            let t = from + i as i64 * 86_400 / model::SLICES as i64;
            match t {
                _ if (spike_at - 120..spike_at + 240).contains(&t) => Some(Bytes {
                    received: 3_000 * mb,
                    sent: 9 * mb,
                }),
                _ if (now - 9 * 3600..now - 8 * 3600).contains(&t) => None,
                _ => Some(Bytes {
                    received: (140 + (i as u64 * 37) % 90) * mb,
                    sent: (14 + (i as u64 * 13) % 20) * mb,
                }),
            }
        })
        .collect();
    let address = |a: &str| a.parse().expect("a scene address");
    let steam = ProgramTraffic {
        program: "/usr/bin/steam".into(),
        owner: Some("Steam".into()),
        received: 3_060 * mb,
        sent: 9 * mb,
        destinations: vec![
            DestinationTraffic {
                address: address("8.8.8.8"),
                received: 2_700 * mb,
                sent: 6 * mb,
            },
            DestinationTraffic {
                address: address("1.0.0.1"),
                received: 360 * mb,
                sent: 3 * mb,
            },
        ],
    };
    let firefox = ProgramTraffic {
        program: "/usr/lib/firefox/firefox".into(),
        owner: None,
        received: 2 * mb,
        sent: mb / 5,
        destinations: vec![DestinationTraffic {
            address: address("1.1.1.1"),
            received: 2 * mb,
            sent: mb / 5,
        }],
    };
    let spike = Spike {
        from: spike_at,
        to: spike_at + 179,
        moved: Bytes {
            received: 3_062 * mb,
            sent: 9 * mb,
        },
        top: Some(steam.clone()),
        destination_name: Some("dns.google".into()),
    };
    let interface = |name: &str, received, sent| Interface {
        name: name.into(),
        received: Reading::Value(received),
        sent: Reading::Value(sent),
        seconds: 1,
    };
    let connection = |local: &str, remote: &str, pid, name: &str| {
        Arc::new(Connection {
            protocol: Protocol::Tcp,
            local: local.parse().expect("a scene address"),
            remote: remote.parse().expect("a scene address"),
            state: Tcp::Established,
            holder: Holder::Process {
                id: ProcessId { pid, start: 1 },
                name: name.into(),
            },
        })
    };
    let sample = NetSample {
        time: now,
        interfaces: Reading::Value(vec![interface("wlan0", 2_400_000, 180_000), interface("eth0", 0, 0)]),
        connections: Reading::Value(Arc::new(Connections {
            list: vec![
                connection("192.168.1.20:50412", "8.8.8.8:443", 2210, "steam"),
                connection("192.168.1.20:50398", "1.1.1.1:443", 3301, "firefox"),
            ],
        })),
        traffic: Reading::Unsupported,
    };
    let hour = Summary {
        seconds: 3480,
        interfaces: vec![
            InterfaceSummary {
                name: "wlan0".into(),
                received: Some(1_900 * mb),
                sent: Some(60 * mb),
                last_seen: now,
            },
            InterfaceSummary {
                name: "eth0".into(),
                received: Some(0),
                sent: Some(0),
                last_seen: now,
            },
            InterfaceSummary {
                name: "tun0".into(),
                received: Some(12 * mb),
                sent: Some(3 * mb),
                last_seen: now - 1_800,
            },
        ],
        connections: Some(14),
        traffic: None,
    };
    let span = ve_engine::ui::Span {
        from: spike.from,
        to: spike.to,
    };
    let programs = model::Programs {
        list: vec![steam.clone(), firefox],
        seconds: None,
        other: Bytes { received: 3 * mb, sent: 0 },
        new: HashSet::from([steam.program.clone()]),
    };
    let program = model::Program {
        program: steam.program.to_string(),
        graph: (0..model::PROGRAM_SLICES)
            .map(|i| {
                Some(Bytes {
                    received: if (74..77).contains(&i) { 1_000 * mb } else { 0 },
                    sent: if (74..77).contains(&i) { 3 * mb } else { 0 },
                })
            })
            .collect(),
        destinations: vec![
            model::Destination {
                address: address("8.8.8.8"),
                name: Some("dns.google".into()),
                received: 2_700 * mb,
                sent: 6 * mb,
                new: true,
            },
            model::Destination {
                address: address("1.0.0.1"),
                name: None,
                received: 360 * mb,
                sent: 3 * mb,
                new: false,
            },
        ],
        new: true,
    };
    s.span = Some(span);
    s.network.show(View {
        from,
        to,
        graph,
        spikes: vec![spike],
        new: vec![New {
            time: now - 90 * 60,
            program: "/usr/bin/rsync".into(),
            destination: None,
        }],
        programs: Arc::new(programs),
        sample: Some(sample),
        hour: Some(hour),
        program: Some(program),
        complete: false,
    });
    s.selection = Some(rows::selection(&steam));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Reading as EngineReading;
    use crate::{hooks, keys, shell};
    use rune::{App, AppSpec, Env, Runtime};

    fn runtime(dark: bool) -> Runtime<State> {
        let spec = AppSpec {
            poll: Some(hooks::poll),
            ..AppSpec::new("network", theme::WINDOW, State::default, shell::view)
        };
        let mut rt = App::new(spec)
            .on_key_capture(keys::capture)
            .init(|| {
                let mut s = State {
                    reading: EngineReading {
                        now: 1_765_402_400,
                        ..EngineReading::default()
                    },
                    ..State::default()
                };
                s.page = Page::Network;
                scene(&mut s);
                s
            })
            .headless_runtime(
                theme::WINDOW,
                Env {
                    system_dark: dark,
                    scale: 1.0,
                },
            );
        for i in 0..100 {
            rt.frame(0.016 * f64::from(i));
            if rt.state.network.programs.as_ref().is_some_and(|t| t.sort().is_some()) {
                break;
            }
        }
        rt.frame(2.0);
        rt
    }

    #[test]
    fn the_page_draws_the_spans_programs_and_the_inspector_its_destinations() {
        for dark in [false, true] {
            let rt = runtime(dark);
            let tree = rt.a11y_json();
            for words in [
                "Traffic per Program",
                "Steam › steam",
                "TCP only, your processes",
                "Complete Traffic…",
                "Destinations (2)",
                "dns.google",
                "1.0.0.1",
                "Back to Live",
            ] {
                assert!(tree.contains(words), "{words} missing (dark={dark})");
            }
            assert!(rt.presented("dock/lane/network").is_some());
            assert!(rt.presented("network/graph").is_some());
        }
    }

    #[test]
    fn back_to_live_clears_the_span() {
        let mut rt = runtime(false);
        assert!(rt.state.span.is_some());
        rt.click("dock/live");
        rt.frame(2.1);
        assert_eq!(rt.state.span, None);
        assert_eq!(rt.state.moment, Moment::Live);
    }

    #[test]
    fn a_drag_across_the_graph_sets_the_span_and_a_click_on_the_spike_mark_chooses_the_spike() {
        let mut rt = runtime(false);
        rt.click("dock/live");
        rt.frame(2.1);
        let (x, y) = rt.find("network/graph").expect("the graph is drawn");
        rt.pointer_down(x - 100.0, y);
        rt.pointer_move(x + 100.0, y);
        rt.pointer_up(x + 100.0, y);
        rt.frame(2.2);
        let span = rt.state.span.expect("a drag sets the Span");
        assert!(span.to - span.from > 3_600, "{span:?}");
        // A click on the spike's mark, at the top of the graph three hours before its end.
        let spike = rt.state.network.view.spikes[0].clone();
        let chosen = Some(ve_engine::ui::Span {
            from: spike.from,
            to: spike.to,
        });
        let ([left, top, w, _], _) = rt.presented("network/graph").unwrap();
        let v = rt.state.network.view.clone();
        let x = left + graph::x_of(spike.from, w, v.from, v.to) + 1.0;
        rt.pointer_down(x, top + 2.0);
        rt.pointer_up(x, top + 2.0);
        rt.frame(2.3);
        assert_eq!(rt.state.span, chosen);
        // And the spike's button under the graph, after Back to Live.
        rt.click("dock/live");
        rt.frame(2.4);
        rt.click("network/spike/0");
        rt.frame(2.5);
        assert_eq!(rt.state.span, chosen);
    }

    #[test]
    fn the_complete_traffic_button_explains_first() {
        let mut rt = runtime(false);
        rt.click("network/complete");
        rt.frame(2.1);
        assert!(rt.state.network.explain);
        assert_eq!(crate::commands::status(&rt.state).dialogs, ["Complete Traffic"]);
        assert!(rt.a11y_json().contains("asks for your password once"));
        rt.click("network/complete/cancel");
        rt.frame(2.2);
        assert!(!rt.state.network.explain);
    }

    #[test]
    fn the_inspector_facts_say_what_the_program_moved_in_the_span() {
        let rt = runtime(false);
        let facts = facts(&rt.state);
        let get = |label: &str| facts.iter().find(|(l, _)| l == label).map(|(_, v)| v.clone());
        assert_eq!(get("Owner").as_deref(), Some("Steam"));
        assert_eq!(get("Received"), Some(size(3_060 * 1024 * 1024)));
        assert_eq!(get("Destinations").as_deref(), Some("2"));
    }
}
