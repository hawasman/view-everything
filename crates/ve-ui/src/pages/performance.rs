//! Performance (#97): the system at the Moment (CPU per core, memory composition, throughput
//! per disk, sensors) and its Processes on the shared table, with the page's lane on the
//! Timeline dock: the last hour of CPU use, which a press, drag or arrow key scrubs to a past
//! Moment. A Process clicked (or followed from the Overview's slowing answer) shows its command
//! line, user, start, parent and readings in the Inspector.
//!
//! What it shows is read in `poll` from the Performance recorder (its own lock, never the
//! Index's); a Process's command line and user are read off the UI thread.

use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use rune::{Cx, El, ScrollSpec, Waker, col, el, row, text};
use ve_engine::Engine;
use ve_engine::format::size;
use ve_engine::perf::{CoreKind, Cpu, Details, Disk, Memory, ProcessId, Processes, RETAINED, Reading, Sample};
use ve_engine::timeline::Moment;
use ve_engine::ui::Page;

use super::{PageDef, RailGroup};
use crate::state::State;
use crate::table::{self, Table};
use crate::theme::{self, Palette};
use crate::widgets::{self, caption};

mod format;
mod lane;
mod processes;

use format::{UNKNOWN, UNSUPPORTED, bytes, core_summary, duration, io_rate, process_share, rate, share, total, when};
use lane::Lane;
use processes::{COLUMNS, FIRST_SORT, ProcessRows};

pub const PAGE: PageDef = PageDef {
    page: Page::Performance,
    title: "Performance",
    // The Module's name (CONTEXT.md, ADR-0015), as the page title says it (#155).
    rail: Some("Performance"),
    group: Some(RailGroup::Performance),
    has_query: false,
    foot: false,
    shown: |s| s.reading.has_performance,
    view,
    lane: Some(lane::view),
    facts: Some(facts),
    inspector_body: None,
};

/// The Processes table's key.
const TABLE: &str = "performance/processes";
/// Height of the Processes table: about a dozen rows, the page scrolling around it.
const PROCESSES_H: f32 = 480.0;
/// The table's rows all change every reading: its viewport (about ten rows of six cells) is
/// shaped in one frame rather than over placeholder frames.
const TABLE_BUDGET: usize = 72;

/// The page's state: the Moment's sample and process table, the lane, and the Process the
/// Inspector shows.
#[derive(Default)]
pub struct PerformanceState {
    /// The sample at the Moment; `None` is a gap (or no sample yet).
    pub sample: Option<Arc<Sample>>,
    /// The process table at the Moment.
    pub processes: Option<Arc<Processes>>,
    pub table: Option<Table>,
    pub lane: Lane,
    /// The Moment and newest recorded second the reading above is for.
    read_for: Option<(Moment, i64)>,
    inspected: Option<Inspected>,
    /// Whether this window asked the recorder to record, and to read live (and I/O).
    recording: bool,
    watching: bool,
}

/// The Process the Inspector shows: the table it was found in (for when the Moment moves
/// past its life), and its command line and user once read (`None` while reading,
/// `Some(None)` once it has exited).
struct Inspected {
    id: ProcessId,
    seen: Arc<Processes>,
    details: Option<Option<Details>>,
}

impl PerformanceState {
    /// Shows `sample` and `processes`; the table keeps its sort and selection.
    pub fn show(&mut self, sample: Option<Arc<Sample>>, processes: Option<Arc<Processes>>) {
        self.sample = sample;
        let same = match (&self.processes, &processes) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same && self.table.is_some() {
            return;
        }
        self.processes.clone_from(&processes);
        let rows = Arc::new(ProcessRows { table: processes });
        match &mut self.table {
            Some(t) => t.set_rows(rows),
            None => {
                let mut t = Table::new(TABLE, COLUMNS, rows).budget(TABLE_BUDGET);
                t.sort_by(FIRST_SORT);
                self.table = Some(t);
            }
        }
    }
}

/// A Process's command line and user, read off the UI thread.
static DETAILS: Mutex<Option<(ProcessId, Option<Details>)>> = Mutex::new(None);
static WAKER: OnceLock<Waker> = OnceLock::new();

/// `AppSpec::setup` (through `hooks`): the waker the details reader calls.
pub fn setup(waker: Waker) {
    let _ = WAKER.set(waker);
}

/// `AppSpec::poll` (through `hooks`): turns recording on for the window, reads the Moment's
/// sample and processes while the page shows, and follows the Inspector's Process.
pub fn poll(s: &mut State) -> bool {
    let Some(engine) = s.engine.clone() else {
        return false;
    };
    let perf = &engine.perf;
    let (moment, on) = (s.moment, s.page == Page::Performance);
    let me = &mut s.performance;
    // Recording runs while the window is open, as in rc.1; without it Performance has no data
    // and the rail never shows it. It is a hold apart from keep-in-tray, which a Settings
    // change sets and which otherwise stopped Live for good (#155).
    if !me.recording {
        perf.set_window(true);
        me.recording = true;
    }
    if on != me.watching {
        perf.set_watched(on);
        perf.set_process_io(on);
        me.watching = on;
    }
    if !on {
        return false;
    }
    let mut changed = false;
    let newest = perf.live().map_or(0, |x| x.time);
    if me.read_for != Some((moment, newest)) {
        me.read_for = Some((moment, newest));
        if me.lane.now != newest {
            me.lane = Lane::read(perf, newest);
        }
        me.show(perf.at(moment), perf.processes(moment));
        changed = true;
    }
    changed | follow(s, &engine)
}

/// Follows the Process the Inspector shows: finds it in the Moment's table, reads its command
/// line and user off the UI thread, and names it when what put it there gave no name (the
/// Overview's slowing answer gives only a PID).
fn follow(s: &mut State, engine: &Arc<Engine>) -> bool {
    let pid = match &s.selection {
        Some(sel) if sel.kind == "Process" => sel.id.parse::<u32>().ok(),
        _ => None,
    };
    let (me, selection) = (&mut s.performance, &mut s.selection);
    let Some(pid) = pid else {
        return me.inspected.take().is_some();
    };
    let mut changed = false;
    if me.inspected.as_ref().is_none_or(|i| i.id.pid != pid) {
        let found = me.processes.as_ref().and_then(|t| Some((t.clone(), t.by_pid(pid)?.id)));
        me.inspected = found.map(|(seen, id)| {
            let engine = engine.clone();
            let _ = thread::Builder::new().name("ve-perf-details".into()).spawn(move || {
                let details = engine.perf.details(id);
                *DETAILS.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, details));
                if let Some(wake) = WAKER.get() {
                    wake();
                }
            });
            Inspected { id, seen, details: None }
        });
        changed = true;
    }
    if let Some(i) = &mut me.inspected {
        if i.details.is_none() {
            let mut slot = DETAILS.lock().unwrap_or_else(|e| e.into_inner());
            if slot.as_ref().is_some_and(|(id, _)| *id == i.id) {
                i.details = slot.take().map(|(_, d)| d);
                changed = true;
            }
        }
        if let Some(sel) = selection.as_mut().filter(|sel| sel.name.is_empty())
            && let Some(p) = i.seen.get(i.id)
        {
            sel.name = p.name.to_string();
            changed = true;
        }
    }
    changed
}

/// The Inspector's facts for the Process it shows: its identity and details, and its readings
/// at the Moment, "—" where it is not in the Moment's table.
fn facts(s: &State) -> Vec<(String, String)> {
    let Some(pid) = s
        .selection
        .as_ref()
        .filter(|x| x.kind == "Process")
        .and_then(|x| x.id.parse::<u32>().ok())
    else {
        return Vec::new();
    };
    let me = &s.performance;
    let current = me.processes.as_deref().and_then(|t| Some((t, t.by_pid(pid)?)));
    let inspected = me.inspected.as_ref().filter(|i| i.id.pid == pid);
    let Some((table, process)) = current.or_else(|| {
        let i = inspected?;
        Some((&*i.seen, i.seen.get(i.id)?))
    }) else {
        return vec![("Readings".into(), "Not in the Moment's table".into())];
    };
    let unknown = || UNKNOWN.to_owned();
    let details = inspected.and_then(|i| i.details.as_ref());
    let read = details.and_then(Option::as_ref);
    let parent = match process.ppid {
        0 => "none".to_owned(),
        ppid => match table.by_pid(ppid) {
            Some(parent) => format!("{} · PID {ppid}", parent.name),
            None => format!("PID {ppid}"),
        },
    };
    let readings = current.map(|(_, p)| p);
    let mut facts = Vec::new();
    if matches!(details, Some(None)) {
        facts.push(("State".to_owned(), "Exited".to_owned()));
    }
    facts.extend(
        [
            (
                "Command line",
                read.and_then(|d| d.command.value().cloned()).unwrap_or_else(unknown),
            ),
            ("User", read.and_then(|d| d.user.value().cloned()).unwrap_or_else(unknown)),
            ("Started", table.started(process).map_or_else(unknown, |t| when(t, s.reading.now))),
            ("Parent", parent),
            ("CPU time", duration(table.cpu_seconds(process))),
            ("CPU", readings.map_or_else(unknown, |p| process_share(&p.cpu))),
            ("Memory", readings.map_or_else(unknown, |p| bytes(&p.rss))),
            ("Read", readings.map_or_else(unknown, |p| io_rate(&p.io, |i| i.read))),
            ("Write", readings.map_or_else(unknown, |p| io_rate(&p.io, |i| i.write))),
        ]
        .map(|(label, value)| (label.to_owned(), value)),
    );
    facts
}

fn view(s: &State, _: &mut Cx<State>, p: &Palette) -> El {
    let me = &s.performance;
    let now = s.reading.now;
    let facts = match (s.moment, &me.sample) {
        (Moment::Live, Some(x)) => format!("Live · sampled at {}", when(x.time, now)),
        (Moment::Live, None) => "Live · no sample yet".to_owned(),
        (Moment::At(t), _) => format!("At {}", when(t, now)),
    };
    let page = col()
        .key("page/performance")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .gap(theme::GAP)
        .child(
            col()
                .key("performance/head")
                .w_full()
                .gap(theme::TIGHT)
                .child(widgets::page_title(PAGE.title, p))
                .child(caption(&facts, p).key("performance/facts")),
        );
    let Some(x) = &me.sample else {
        let why = match s.moment {
            Moment::Live => "No sample yet: the first arrives within two seconds of recording.".to_owned(),
            Moment::At(t) => format!("No sample at {}: nothing was recorded that second.", when(t, now)),
        };
        return page.child(caption(&why, p).key("performance/empty").wrap());
    };
    page.child(kpis(x, p))
        .child(
            row()
                .key("performance/middle")
                .w_full()
                .gap(theme::GAP)
                .items_start()
                .child(cpu_panel(&x.cpu, p))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(theme::GAP)
                        .child(memory_panel(&x.memory, p))
                        .child(disks_panel(&x.disks, p))
                        .child(sensors_panel(x, p)),
                ),
        )
        .child(processes_panel(s, x, p))
}

/// A card: the surface every panel sits on.
fn card(key: &str, p: &Palette) -> El {
    col()
        .key(key)
        .padding(theme::CARD_PAD)
        .gap(theme::GAP)
        .radius(theme::RADIUS_CARD)
        .fill(p.surface)
        .border(1.0, p.border)
}

fn section(words: &str, p: &Palette) -> El {
    text(words).font(theme::SECTION).color(p.text)
}

/// A label at the start, its value at the end.
fn fact_row(label: &str, value: &str, p: &Palette) -> El {
    row()
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(text(label).font(theme::BODY).color(p.muted))
        .child(el().grow(1.0))
        .child(text(value).font(theme::BODY).color(p.text).nowrap())
}

/// A fixed-width cell with its text at the end.
fn end(width: f32, words: &str, ink: rune::Color) -> El {
    row()
        .w(width)
        .justify_end()
        .child(text(words).font(theme::BODY).color(ink).nowrap())
}

/// A data bar: `rule` track, accent fill for `value` (0 to 1); unknown leaves it empty.
fn bar(value: Option<f32>, p: &Palette) -> El {
    let track = row().grow(1.0).min_w(0.0).h(6.0).radius(3.0).fill(p.rule).clip_x();
    match value {
        Some(v) => track.child(el().h_full().w_frac(v.clamp(0.0, 1.0)).fill(p.accent)),
        None => track,
    }
}

fn kpis(x: &Sample, p: &Palette) -> El {
    let (cpu, cores) = match &x.cpu {
        Reading::Value(c) => (share(&c.busy), core_summary(c)),
        Reading::Unsupported => (UNSUPPORTED.to_owned(), String::new()),
    };
    let (memory, of) = match &x.memory {
        Reading::Value(m) => (size(m.used), format!("of {}", size(m.total))),
        Reading::Unsupported => (UNSUPPORTED.to_owned(), String::new()),
    };
    let swap = match x.memory.value().map(|m| &m.swap) {
        Some(Reading::Value(swap)) if swap.total == 0 => ("none".to_owned(), String::new()),
        Some(Reading::Value(swap)) => (size(swap.used), format!("of {}", size(swap.total))),
        Some(Reading::Unsupported) | None => (UNSUPPORTED.to_owned(), String::new()),
    };
    let disk = match &x.disks {
        Reading::Value(d) => (rate(&total(d, |d| &d.read)), format!("written {}", rate(&total(d, |d| &d.write)))),
        Reading::Unsupported => (UNSUPPORTED.to_owned(), String::new()),
    };
    let mut strip = row().key("performance/kpis").w_full().gap(theme::GAP);
    for (label, (figure, note)) in [
        ("CPU", (cpu, cores)),
        ("Memory used", (memory, of)),
        ("Swap used", swap),
        ("Disks read", disk),
    ] {
        strip = strip.child(
            card(&format!("performance/kpi/{label}"), p)
                .grow(1.0)
                .min_w(0.0)
                .gap(theme::TIGHT)
                .child(caption(label, p))
                .child(text(figure.as_str()).font(theme::KPI).color(p.text).nowrap())
                .child(caption(&note, p).truncate()),
        );
    }
    strip
}

fn cpu_panel(cpu: &Reading<Cpu>, p: &Palette) -> El {
    let panel = card("performance/cpu", p).grow(1.0).min_w(0.0).child(section("CPU", p));
    let Reading::Value(cpu) = cpu else {
        return panel.child(caption(UNSUPPORTED, p));
    };
    let told_apart = cpu.cores.iter().any(|c| c.kind != CoreKind::Unknown);
    let groups: Vec<(Option<&str>, Vec<&ve_engine::perf::Core>)> = if told_apart {
        [
            ("Performance cores", CoreKind::Performance),
            ("Efficiency cores", CoreKind::Efficiency),
            ("Other cores", CoreKind::Unknown),
        ]
        .into_iter()
        .map(|(label, kind)| (Some(label), cpu.cores.iter().filter(|c| c.kind == kind).collect::<Vec<_>>()))
        .filter(|(_, cores)| !cores.is_empty())
        .collect()
    } else {
        vec![(None, cpu.cores.iter().collect())]
    };
    let core = |c: &ve_engine::perf::Core| {
        let prefix = match c.kind {
            CoreKind::Performance => "P",
            CoreKind::Efficiency => "E",
            CoreKind::Unknown => "CPU ",
        };
        row()
            .grow(1.0)
            .min_w(0.0)
            .h(24.0)
            .gap(theme::INNER)
            .center_y()
            .child(text(format!("{prefix}{}", c.id)).font(theme::BODY).color(p.muted).nowrap().w(56.0))
            .child(bar(c.busy.value().copied(), p))
            .child(end(44.0, &share(&c.busy), p.text))
    };
    let mut body = col().w_full().gap(theme::GAP);
    for (label, cores) in groups {
        let mut group = col().w_full().gap(theme::TIGHT);
        if let Some(label) = label {
            group = group.child(caption(label, p));
        }
        // Two cores a row.
        for pair in cores.chunks(2) {
            let mut line = row().w_full().gap(theme::GAP);
            for c in pair {
                line = line.child(core(c));
            }
            if pair.len() == 1 {
                line = line.child(el().grow(1.0));
            }
            group = group.child(line);
        }
        body = body.child(group);
    }
    panel.child(body)
}

fn memory_panel(memory: &Reading<Memory>, p: &Palette) -> El {
    let panel = card("performance/memory", p).w_full().child(section("Memory", p));
    let Reading::Value(m) = memory else {
        return panel.child(caption(UNSUPPORTED, p));
    };
    let part = |bytes: u64| if m.total == 0 { 0.0 } else { bytes as f32 / m.total as f32 };
    let cache = p.accent.alpha(0.4);
    let legend = |color: rune::Color, label: &str, bytes: u64| {
        row()
            .w_full()
            .gap(theme::INNER)
            .center_y()
            .child(el().size(10.0, 10.0).radius(theme::RADIUS_CHIP / 2.0).fill(color))
            .child(fact_row(label, &size(bytes), p).grow(1.0))
    };
    let swap = match &m.swap {
        Reading::Value(swap) if swap.total == 0 => "no swap".to_owned(),
        Reading::Value(swap) => format!("{} of {}", size(swap.used), size(swap.total)),
        Reading::Unsupported => UNSUPPORTED.to_owned(),
    };
    panel.child(
        col()
            .w_full()
            .gap(theme::INNER)
            .child(
                row()
                    .w_full()
                    .h(10.0)
                    .radius(theme::RADIUS_CHIP)
                    .fill(p.rule)
                    .clip_x()
                    .child(el().h_full().w_frac(part(m.used)).fill(p.accent))
                    .child(el().h_full().w_frac(part(m.cache)).fill(cache)),
            )
            .child(legend(p.accent, "Used", m.used))
            .child(legend(cache, "Cache and buffers", m.cache))
            .child(legend(p.rule, "Free", m.free))
            .child(fact_row(
                "Available",
                &m.available.value().map_or_else(|| UNKNOWN.to_owned(), |&a| size(a)),
                p,
            ))
            .child(fact_row("Swap used", &swap, p)),
    )
}

fn disks_panel(disks: &Reading<Vec<Disk>>, p: &Palette) -> El {
    let panel = card("performance/disks", p).w_full().child(section("Disks", p));
    let d = match disks {
        Reading::Unsupported => return panel.child(caption(UNSUPPORTED, p)),
        Reading::Value(d) if d.is_empty() => return panel.child(caption("No disks", p)),
        Reading::Value(d) => d,
    };
    let mut list = col().w_full().child(
        row()
            .w_full()
            .h(24.0)
            .center_y()
            .child(text("Device").font(theme::SMALL).color(p.muted).grow(1.0))
            .child(row().w(110.0).justify_end().child(text("Read").font(theme::SMALL).color(p.muted)))
            .child(row().w(110.0).justify_end().child(text("Write").font(theme::SMALL).color(p.muted))),
    );
    for disk in d {
        list = list.child(
            row()
                .w_full()
                .h(28.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], p.rule)
                .child(text(&*disk.name).font(theme::BODY).color(p.text).truncate().grow(1.0).min_w(0.0))
                .child(end(110.0, &rate(&disk.read), p.text))
                .child(end(110.0, &rate(&disk.write), p.text)),
        );
    }
    panel.child(list)
}

/// GPU, temperatures and power: no reader yet, so each says so.
fn sensors_panel(x: &Sample, p: &Palette) -> El {
    let show = |r: &Reading<f32>, unit: &str| r.value().map_or_else(|| UNSUPPORTED.to_owned(), |v| format!("{v:.0} {unit}"));
    card("performance/sensors", p)
        .w_full()
        .gap(theme::INNER)
        .child(section("Sensors", p))
        .child(fact_row("GPU", &show(&x.gpu, "%"), p))
        .child(fact_row("Temperature", &show(&x.temperature, "°C"), p))
        .child(fact_row("Power", &show(&x.power, "W"), p))
}

fn processes_panel(s: &State, x: &Sample, p: &Palette) -> El {
    let note = match (s.moment, &x.processes) {
        (_, Reading::Unsupported) => String::new(),
        (Moment::Live, _) => format!(
            "{} running · I/O is read while this page is open",
            s.performance.table.as_ref().map_or(0, Table::len)
        ),
        (Moment::At(_), Reading::Value(t)) => {
            format!("The top {RETAINED} by CPU and memory, as read at {}", when(t.time, s.reading.now))
        }
    };
    let head = row()
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(section("Processes", p))
        .child(el().grow(1.0))
        .child(caption(&note, p).key("performance/processes/note"));
    let panel = card("performance/processes-panel", p).w_full().child(head);
    if matches!(x.processes, Reading::Unsupported) {
        return panel.child(caption(UNSUPPORTED, p));
    }
    panel.child(col().w_full().h(PROCESSES_H).child(table::view(
        s,
        |s| s.performance.table.as_ref(),
        |s| s.performance.table.as_mut(),
        p,
    )))
}

/// The `performance` scene: a machine at work, its busiest Process in the Inspector.
pub fn scene(s: &mut State) {
    use ve_engine::perf::{Core, Io, Process, Swap};
    let now = s.reading.now;
    s.reading.has_performance = true;
    let cores = (0..8)
        .map(|id| Core {
            id,
            kind: if id < 4 { CoreKind::Performance } else { CoreKind::Efficiency },
            busy: Reading::Value([0.92, 0.35, 0.18, 0.64, 0.08, 0.12, 0.05, 0.21][id as usize]),
        })
        .collect();
    let names = [
        "cargo",
        "rustc",
        "firefox",
        "plasmashell",
        "kwin_wayland",
        "pipewire",
        "code",
        "systemd",
        "Xwayland",
        "baloo_file",
        "thunderbird",
        "dolphin",
        "konsole",
        "NetworkManager",
        "dbus-daemon",
        "tracker-miner",
        "steam",
        "discord",
        "spotify",
        "ssh-agent",
    ];
    let list = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let i = i as u32;
            Process {
                id: ProcessId {
                    pid: 400 + i * 37,
                    start: 1_000 + u64::from(i) * 500,
                },
                ppid: if i == 0 { 0 } else { 400 },
                name: Arc::from(*name),
                cpu: Reading::Value(0.31 / (1.0 + i as f32 * 0.9)),
                rss: Reading::Value((2_400 - u64::from(i) * 110) * 1_048_576),
                cpu_ticks: 120_000 / (u64::from(i) + 1),
                io: if i % 4 == 3 {
                    Reading::Unsupported
                } else {
                    Reading::Value(Io {
                        read: 3_200_000 / (u64::from(i) + 1),
                        write: 410_000 / (u64::from(i) + 2),
                    })
                },
            }
        })
        .collect();
    let processes = Arc::new(Processes {
        time: now,
        boot_time: Some(now - 6 * 3600),
        ticks_per_second: 100,
        list,
    });
    let gib = 1_073_741_824;
    let sample = Arc::new(Sample {
        time: now,
        cpu: Reading::Value(Cpu {
            busy: Reading::Value(0.32),
            cores,
        }),
        memory: Reading::Value(Memory {
            total: 32 * gib,
            used: 14 * gib,
            cache: 9 * gib,
            free: 9 * gib,
            available: Reading::Value(17 * gib),
            swap: Reading::Value(Swap {
                total: 8 * gib,
                used: gib / 4,
            }),
        }),
        disks: Reading::Value(vec![
            Disk {
                name: Arc::from("nvme0n1"),
                read: Reading::Value(48_000_000),
                write: Reading::Value(6_500_000),
            },
            Disk {
                name: Arc::from("sda"),
                read: Reading::Value(0),
                write: Reading::Value(120_000),
            },
        ]),
        gpu: Reading::Unsupported,
        temperature: Reading::Unsupported,
        power: Reading::Unsupported,
        processes: Reading::Value(processes.clone()),
        network: Reading::Unsupported,
        connections: Reading::Unsupported,
        traffic: Reading::Unsupported,
    });
    // The last hour: quiet, then a load that rose 20 minutes ago, a gap of a few minutes.
    let peaks = (0..lane::COLUMNS)
        .map(|i| match i {
            300..340 => None,
            800.. => Some(0.55 + 0.35 * ((i as f32) * 0.37).sin().abs()),
            _ => Some(0.08 + 0.06 * ((i as f32) * 0.21).sin().abs()),
        })
        .collect();
    s.performance.lane = Lane {
        peaks: Arc::new(peaks),
        recorded: 3480,
        from: now - ve_engine::perf::SPAN + 1,
        now,
    };
    s.performance.show(Some(sample), Some(processes.clone()));
    s.selection = Some(processes::selection(&processes.list[0]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Reading as EngineReading;
    use crate::{hooks, keys, shell};
    use rune::{App, AppSpec, Env, Runtime};

    fn runtime(dark: bool) -> Runtime<State> {
        runtime_sized(dark, theme::WINDOW)
    }

    fn runtime_sized(dark: bool, size: (f32, f32)) -> Runtime<State> {
        let spec = AppSpec {
            poll: Some(hooks::poll),
            ..AppSpec::new("performance", theme::WINDOW, State::default, shell::view)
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
                s.page = Page::Performance;
                scene(&mut s);
                s
            })
            .headless_runtime(
                size,
                Env {
                    system_dark: dark,
                    scale: 1.0,
                },
            );
        for i in 0..100 {
            rt.frame(0.016 * f64::from(i));
            if rt.state.performance.table.as_ref().is_some_and(|t| t.sort().is_some()) {
                break;
            }
        }
        rt.frame(2.0);
        rt
    }

    #[test]
    fn the_page_draws_its_readings_and_the_busiest_process_first() {
        for dark in [false, true] {
            let rt = runtime(dark);
            let tree = rt.a11y_json();
            for words in [
                "Memory used",
                "Cache and buffers",
                "nvme0n1",
                "Performance cores",
                "CPU ↓",
                "20 running",
            ] {
                assert!(tree.contains(words), "{words} missing (dark={dark})");
            }
            let t = rt.state.performance.table.as_ref().unwrap();
            assert_eq!(t.sort(), Some(FIRST_SORT));
            assert!(rt.presented("dock/lane/performance").is_some());
        }
    }

    #[test]
    fn the_inspector_lists_the_process_facts() {
        let rt = runtime(false);
        let tree = rt.a11y_json();
        for words in ["Command line", "CPU time", "Parent", "cargo"] {
            assert!(tree.contains(words), "{words} missing");
        }
        let facts = facts(&rt.state);
        assert_eq!(facts.iter().find(|(l, _)| l == "Parent").map(|(_, v)| v.as_str()), Some("none"));
        assert_eq!(facts.iter().find(|(l, _)| l == "CPU").map(|(_, v)| v.as_str()), Some("31.0 %"));
    }

    #[test]
    fn a_press_on_the_lane_moves_the_moment_and_end_returns_to_live() {
        let mut rt = runtime(false);
        rt.click("dock/lane/performance");
        rt.frame(2.1);
        let Moment::At(t) = rt.state.moment else {
            panic!("the Moment stayed Live");
        };
        assert!(t <= rt.state.performance.lane.now);
        rt.key(rune::KeyEvent {
            key: rune::Key::End,
            mods: rune::Mods::default(),
        });
        rt.frame(2.2);
        assert_eq!(rt.state.moment, Moment::Live);
    }

    #[test]
    fn new_readings_keep_the_selected_process_selected() {
        // Tall enough that the table's first row is in view without scrolling the page.
        let mut rt = runtime_sized(false, (1440.0, 2000.0));
        rt.click(&format!("{TABLE}/r0"));
        rt.frame(2.1);
        let me = &mut rt.state.performance;
        let old = me.processes.clone().unwrap();
        // The next reading: the same processes, the busiest gone quiet, one new.
        let mut next = (*old).clone();
        next.list[0].cpu = Reading::Value(0.0);
        let mut new = next.list[1].clone();
        new.id.pid = 9_999;
        next.list.push(new);
        me.show(me.sample.clone(), Some(Arc::new(next)));
        let t = me.table.as_ref().unwrap();
        assert_eq!(t.len(), 21);
        assert_eq!(t.selection().count(), 1);
        let id = t.selected_ids().next().unwrap();
        assert_eq!(me.processes.as_ref().unwrap().list[id as usize].id, old.list[0].id);
    }
}
