//! What the Overview shows, read off the UI thread: the Index's summary (one pass, recomputed per
//! Index generation), the Locations, the three answers, what the Cleaner found and the Trash.
//! [`start`] runs the reader; it hands the window a new [`Overview`] whenever one changed.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Local;
use rune::AppHandle;
use ve_core::{Capacity, Index, Query, QueryContext};
use ve_engine::ui::Selection;
use ve_engine::{Engine, Phase};
use ve_scan::VolumeInfo;
use ve_ui_model::dashboard_summary::{
    Answer, Cleanable, Fullest, Question, Summary, disk_answer, group_by_filesystem, rank, slowing_answer, summarize, talker,
    talking_answer,
};
use ve_ui_model::inspected::Inspected;
use ve_ui_model::locations::volume_name;
use ve_ui_model::settings::Settings;

use crate::state::State;

/// Never recompute the summary more often than this while the Index is being filled; a
/// computation that took long waits proportionally longer.
const MIN_GAP: Duration = Duration::from_secs(2);
/// How often the reader looks again while nothing asks it to.
const TICK: Duration = Duration::from_millis(500);
/// Seconds the slowing and talking answers stand before they are read again.
const MACHINE_EVERY: i64 = 5;
/// Seconds the mounted Volumes stand before they are listed again.
const MOUNTS_EVERY: i64 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Volume,
    Network,
    Remote,
}

/// A Location's bar: its Categories, the used space no Entry accounts for (Unindexed Space), and
/// what is free. The parts add up to the capacity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lane {
    pub categories: [u64; 8],
    pub unindexed: u64,
    pub free: u64,
}

impl Lane {
    /// Splits a Location of `capacity` given the On-disk Size of its files per Category. Without
    /// a capacity (never synced, or a Remote) the bar is only the Categories.
    pub fn new(mut categories: [u64; 8], capacity: Option<Capacity>) -> Lane {
        let Some(capacity) = capacity else {
            return Lane {
                categories,
                unindexed: 0,
                free: 0,
            };
        };
        let total = capacity.total;
        let used = total.saturating_sub(capacity.free);
        let indexed: u64 = categories.iter().sum();
        // More indexed than the Location holds (a stale Index, sparse files): scale it to fit.
        if indexed > total {
            for c in &mut categories {
                *c = (*c as u128 * total as u128 / indexed as u128) as u64;
            }
        }
        let indexed: u64 = categories.iter().sum();
        // Whatever used space the Entries do not explain is Unindexed Space; the rest is free.
        let unindexed = used.saturating_sub(indexed);
        Lane {
            categories,
            unindexed,
            free: total - indexed - unindexed,
        }
    }

    pub fn total(&self) -> u64 {
        self.categories.iter().sum::<u64>() + self.unindexed + self.free
    }
}

/// One row of the Locations panel: a Remote, or a filesystem with the Volumes mounted from it
/// (btrfs subvolumes and bind mounts share one capacity, so they share one row).
#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    /// Identity of the first Volume, or the Remote.
    pub identity: String,
    pub name: String,
    pub kind: Kind,
    pub online: bool,
    /// Last Synced of the least recently synced member.
    pub last_synced: Option<i64>,
    pub indexed: u64,
    pub capacity: Option<Capacity>,
    pub syncing: bool,
    /// Volumes (or Remotes) in this row.
    pub members: usize,
    pub lane: Lane,
}

/// Where the Cleaner's look stands, as the Overview tells it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Finding {
    /// Not looked yet.
    #[default]
    NotYet,
    /// Looking now.
    Looking,
    Found(Cleanable),
    Nothing,
}

/// One of the three answers as the page draws it, with where following it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub answer: Answer,
    pub follow: Option<Selection>,
}

/// One file of Largest files or Recently modified.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub name: String,
    /// The folder holding it, home written as `~`.
    pub folder: String,
    /// The Location it is on.
    pub place: String,
    pub category: ve_core::Category,
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch.
    pub modified: i64,
    pub select: Selection,
}

/// One of the Largest Owners.
#[derive(Clone, Debug, PartialEq)]
pub struct Owner {
    pub name: String,
    pub kind: &'static str,
    pub size: u64,
    pub select: Selection,
}

/// Everything the Overview draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overview {
    /// The Index's summary was read at least once.
    pub read: bool,
    pub indexed: u64,
    pub entries: u64,
    /// On-disk Size per Category, in `Category::ALL` order.
    pub categories: [u64; 8],
    pub locations: Vec<Location>,
    /// The three answers, most severe first.
    pub answers: Vec<Line>,
    pub finding: Finding,
    /// Bytes and items in the Trash, once measured.
    pub trash: Option<(u64, u64)>,
    pub host: Option<String>,
    pub largest: Vec<File>,
    pub owners: Vec<Owner>,
    pub recent: Vec<File>,
    pub recent_error: Option<String>,
    /// The Recently modified Query in force, and whether it is the default one.
    pub recent_query: String,
    pub recent_default: bool,
    pub now: i64,
}

/// The reader's inbox: the Recently modified Query to use from now on.
static QUERIES: OnceLock<Sender<String>> = OnceLock::new();

/// Saves `text` as the Recently modified Query (`None`: the default) and has the reader use it.
pub fn save_recent_query(s: &State, text: Option<String>) -> Result<(), String> {
    let mut settings = Settings::load()?;
    settings.recent_query = text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    match &s.engine {
        Some(engine) => settings.save(|| engine.permissions().list())?,
        None => return Err("no Engine runs in this window".to_owned()),
    }
    if let Some(queries) = QUERIES.get() {
        let _ = queries.send(settings.recent_query_text());
    }
    Ok(())
}

/// Starts the reader.
pub fn start(engine: Arc<Engine>, app: AppHandle<State>) {
    let (queries, requests) = mpsc::channel();
    let _ = queries.send(Settings::load().unwrap_or_default().recent_query_text());
    let _ = QUERIES.set(queries);
    std::thread::Builder::new()
        .name("ve-ui overview".into())
        .spawn(move || Reader::new(engine).run(&requests, &app))
        .expect("spawning the Overview's reader");
}

struct Reader {
    engine: Arc<Engine>,
    // The Engine keeps its Category map to itself: read the same overrides it started with.
    categories: ve_core::CategoryMap,
    host: Option<String>,
    summary: Option<Arc<Summary>>,
    /// The Query and Index generation the summary was computed for.
    computed: Option<(String, u64)>,
    computed_at: Instant,
    gap: Duration,
    query: String,
    mounted: Vec<VolumeInfo>,
    /// When the mounted Volumes were last listed; `None` before the first time.
    mounted_at: Option<i64>,
    machine: Option<(i64, Answer, Answer)>,
    trash: Option<(u64, u64)>,
    trash_moves: Option<u64>,
    shown: Overview,
}

impl Reader {
    fn new(engine: Arc<Engine>) -> Reader {
        Reader {
            engine,
            categories: ve_ui_model::settings::load_categories().unwrap_or_else(|_| ve_core::CategoryMap::builtin()),
            host: hostname(),
            summary: None,
            computed: None,
            computed_at: Instant::now(),
            gap: MIN_GAP,
            query: String::new(),
            mounted: Vec::new(),
            mounted_at: None,
            machine: None,
            trash: None,
            trash_moves: None,
            shown: Overview::default(),
        }
    }

    fn run(mut self, requests: &Receiver<String>, app: &AppHandle<State>) {
        loop {
            match requests.recv_timeout(TICK) {
                Ok(first) => self.query = requests.try_iter().last().unwrap_or(first),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let next = self.read();
            if next != self.shown {
                self.shown = next.clone();
                let next = Arc::new(next);
                app.update_if(move |s, _| {
                    s.overview.data = next;
                    s.page == ve_engine::ui::Page::Overview
                });
            }
        }
    }

    /// Recomputes the summary when the Index or the Query changed, at most every `gap`.
    fn summarize(&mut self) {
        let shared = &self.engine.shared;
        let generation = shared.index.read().generation();
        let same_query = self.computed.as_ref().is_some_and(|(t, _)| *t == self.query);
        if same_query && self.computed.as_ref().is_some_and(|(_, g)| *g == generation) {
            return;
        }
        // The Index keeps changing while it is scanned: don't chase every change.
        if same_query && self.computed_at.elapsed() < self.gap {
            return;
        }
        let categories = &self.categories;
        // Parsed per computation: a relative date such as `dm:today` means today.
        let context = QueryContext::new(categories.clone(), Local::now()).with_duplicates(shared.duplicates.lock().set.clone());
        let (query, error) = match Query::parse(&self.query, &context) {
            Ok(q) => (Some(q), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let summary = summarize(&shared.index.read(), categories, query.as_ref(), error);
        self.gap = MIN_GAP.max(summary.took * 5);
        self.computed = Some((self.query.clone(), summary.generation));
        self.computed_at = Instant::now();
        self.summary = Some(Arc::new(summary));
    }

    /// The slowing and talking answers over the last hour, read again every `MACHINE_EVERY`.
    fn machine(&mut self, now: i64) -> (Answer, Answer) {
        if self.machine.as_ref().is_none_or(|(at, _, _)| now - at >= MACHINE_EVERY) {
            let engine = &self.engine;
            let from = now - ve_engine::perf::SPAN + 1;
            let slowing = slowing_answer(&engine.perf.summary(from, now));
            let talking = talking_answer(
                &engine.net.summary(from, now),
                engine.net.live().and_then(|n| n.connections.value().and_then(|c| talker(c))),
                engine.net.latest_spike(now).as_ref(),
            );
            self.machine = Some((now, slowing, talking));
        }
        let (_, slowing, talking) = self.machine.as_ref().expect("read just now");
        (slowing.clone(), talking.clone())
    }

    fn read(&mut self) -> Overview {
        let now = chrono::Utc::now().timestamp();
        self.summarize();
        if self.mounted_at.is_none_or(|at| now - at >= MOUNTS_EVERY) {
            let mounted = ve_scan::discover_volumes();
            let cleaner = &self.engine.shared.cleaner;
            // The Cleaner looks for Cleanables only once told where; the Overview's Cleanable
            // figure needs that before the Cleaner page is ever opened.
            if self.mounted_at.is_none() {
                let settings = Settings::load().unwrap_or_default();
                let ages = ve_engine::cleaner::Ages {
                    temp_days: settings.cleaner_temp_days,
                    build_days: settings.cleaner_build_days,
                };
                cleaner.configure(ve_ui_model::settings::cleanup_path(), mounted.clone(), ages);
            } else if mounted != self.mounted {
                cleaner.set_volumes(mounted.clone());
            }
            self.mounted = mounted;
            self.mounted_at = Some(now);
        }
        let shared = self.engine.shared.clone();
        let moves = shared.trash_moves.load(Ordering::SeqCst);
        if self.trash_moves != Some(moves) {
            self.trash_moves = Some(moves);
            self.trash = ve_ui_model::trash::size();
        }
        // The Cleaner looks again only when the Index changed, so this follows every Clean.
        ve_engine::cleaner::refresh(&shared);
        let found = shared.cleaner.found();
        let count = found.own.len() + found.admin.len();
        let loading = shared.is_loading() || self.summary.is_none();
        let finding = if shared.cleaner.looking() {
            Finding::Looking
        } else if loading || found.version == 0 {
            Finding::NotYet
        } else if count > 0 {
            let admin: u64 = found.admin.iter().map(|c| c.on_disk).sum();
            let own: u64 = found.own.iter().map(|c| c.on_disk).sum();
            Finding::Found(Cleanable {
                reclaim: own + admin,
                count,
                admin,
            })
        } else {
            Finding::Nothing
        };
        let (slowing, talking) = self.machine(now);

        let summary = self.summary.clone();
        let index = shared.index.read();
        let locations = locations(&index, &shared.status.lock().phase, &self.mounted, summary.as_deref());
        let owner = summary.as_ref().and_then(|s| s.owners.first().cloned());
        let share = |c: &Capacity| c.total.saturating_sub(c.free) as f64 / c.total as f64;
        let fullest = locations
            .iter()
            .filter(|l| l.online)
            .filter_map(|l| l.capacity.filter(|c| c.total > 0).map(|c| (l, c)))
            .max_by(|(_, a), (_, b)| share(a).total_cmp(&share(b)))
            .map(|(l, c)| Fullest {
                identity: &l.identity,
                name: &l.name,
                used: c.total.saturating_sub(c.free),
                total: c.total,
            });
        let cleanable = match finding {
            Finding::NotYet | Finding::Looking => None,
            Finding::Found(c) => Some(c),
            Finding::Nothing => Some(Cleanable::default()),
        };
        let mut answers = [disk_answer(fullest, cleanable, owner.as_ref()), slowing, talking];
        rank(&mut answers);
        let answers = answers
            .into_iter()
            .map(|answer| Line {
                follow: answer.inspect.as_ref().and_then(|i| selection(&index, &locations, i)),
                answer,
            })
            .collect();
        let place = |identity: &str| {
            locations
                .iter()
                .find(|l| l.identity == identity)
                .map_or_else(String::new, |l| l.name.clone())
        };
        let file = |r: &ve_ui_model::dashboard_summary::FileRow| File {
            name: r.name.clone(),
            folder: tilde(&r.folder),
            place: place(&r.volume),
            category: r.category,
            size: r.size,
            modified: r.modified,
            select: Selection {
                kind: "Entry",
                id: Path::new(&r.folder).join(&r.name).display().to_string(),
                name: r.name.clone(),
            },
        };
        let owners = summary.as_ref().map_or_else(Vec::new, |s| {
            s.owners
                .iter()
                .map(|o| Owner {
                    name: o.name.clone(),
                    kind: o.kind.name(),
                    size: o.size,
                    select: entry(&index, o.root),
                })
                .collect()
        });
        drop(index);
        let default = ve_ui_model::settings::default_recent_query();
        Overview {
            read: summary.is_some(),
            indexed: summary.as_ref().map_or(0, |s| s.indexed()),
            entries: summary.as_ref().map_or(0, |s| s.entries),
            categories: summary.as_ref().map_or([0; 8], |s| s.categories.map(|c| c.0)),
            answers,
            finding,
            trash: self.trash,
            host: self.host.clone(),
            largest: summary.as_ref().map_or_else(Vec::new, |s| s.largest.iter().map(file).collect()),
            owners,
            recent: summary.as_ref().map_or_else(Vec::new, |s| s.recent.iter().map(file).collect()),
            recent_error: summary.as_ref().and_then(|s| s.recent_error.clone()),
            recent_default: self.query == default,
            recent_query: self.query.clone(),
            locations,
            now,
        }
    }
}

/// The Inspector's view of an Entry.
fn entry(index: &Index, id: ve_core::EntryId) -> Selection {
    Selection {
        kind: "Entry",
        id: index.path(id).display().to_string(),
        name: index.display_name(id).into_owned(),
    }
}

/// What following an answer shows in the Inspector.
fn selection(index: &Index, locations: &[Location], inspected: &Inspected) -> Option<Selection> {
    Some(match inspected {
        Inspected::Entry(id) if index.is_live(*id) => entry(index, *id),
        Inspected::Location(identity) => Selection {
            kind: "Location",
            id: identity.clone(),
            name: locations
                .iter()
                .find(|l| l.identity == *identity)
                .map_or_else(String::new, |l| l.name.clone()),
        },
        Inspected::Process(p) => Selection {
            kind: "Process",
            id: p.pid.to_string(),
            name: String::new(),
        },
        _ => return None,
    })
}

/// Every Location in the Index, in Index order, the Volumes of one filesystem as one.
fn locations(index: &Index, phase: &Phase, mounted: &[VolumeInfo], summary: Option<&Summary>) -> Vec<Location> {
    let syncing: &[PathBuf] = match phase {
        Phase::Syncing { volumes, .. } => volumes,
        _ => &[],
    };
    let singles: Vec<(Location, String)> = index
        .volumes()
        .map(|(_, v)| {
            let on = mounted.iter().find(|m| m.identity == v.identity);
            let categories = summary.and_then(|s| s.volume(&v.identity)).map_or([0; 8], |s| s.categories);
            let remote = v.remote();
            let name = match (&remote, on) {
                (Some(r), _) => r.display_name(v.name.as_deref()),
                (None, Some(m)) => volume_name(m),
                (None, None) => v.mount.display().to_string(),
            };
            let kind = if remote.is_some() {
                Kind::Remote
            } else if on.is_some_and(|m| m.network) {
                Kind::Network
            } else {
                Kind::Volume
            };
            // A Remote reports no capacity: its bar is only what is indexed.
            let capacity = v.capacity.filter(|_| kind != Kind::Remote);
            let location = Location {
                identity: v.identity.clone(),
                name,
                kind,
                online: v.online,
                last_synced: v.last_synced,
                indexed: categories.iter().sum(),
                capacity,
                syncing: v.online && syncing.contains(&v.mount),
                members: 1,
                lane: Lane::default(),
            };
            (location, on.map_or_else(String::new, |m| m.label.clone()))
        })
        .collect();
    let per_volume = |identity: &str| summary.and_then(|s| s.volume(identity)).map_or([0; 8], |s| s.categories);
    let identities: Vec<&str> = singles.iter().map(|(l, _)| l.identity.as_str()).collect();
    let groups = group_by_filesystem(&identities);
    let mut singles: Vec<Option<(Location, String)>> = singles.into_iter().map(Some).collect();
    let mount_len = |identity: &str| {
        index
            .volume_with_identity(identity)
            .and_then(|id| index.volume(id))
            .map_or(0, |v| v.mount.as_os_str().len())
    };
    groups
        .into_iter()
        .map(|group| {
            let mut parts: Vec<(Location, String)> = group.into_iter().filter_map(|i| singles[i].take()).collect();
            // The shortest mount path (usually `/`) speaks for the filesystem.
            parts.sort_by_key(|(l, _)| mount_len(&l.identity));
            let device = parts[0].1.trim_start_matches("/dev/").to_owned();
            let several = parts.len() > 1;
            let mut categories = [0u64; 8];
            let mut whole: Option<Location> = None;
            for (part, _) in parts {
                for (sum, c) in categories.iter_mut().zip(per_volume(&part.identity)) {
                    *sum += c;
                }
                whole = Some(match whole {
                    None => part,
                    Some(mut w) => {
                        w.indexed += part.indexed;
                        w.online |= part.online;
                        w.last_synced = w.last_synced.min(part.last_synced);
                        w.syncing |= part.syncing;
                        // Every Volume measures the same filesystem: any one's figures will do.
                        w.capacity = w.capacity.or(part.capacity);
                        w.members += part.members;
                        w
                    }
                });
            }
            let mut whole = whole.expect("a group has a member");
            if several && !device.is_empty() {
                whole.name = device;
            }
            whole.lane = Lane::new(categories, whole.capacity);
            whole
        })
        .collect()
}

/// The machine's name, when the system says it.
fn hostname() -> Option<String> {
    let name = std::fs::read_to_string("/etc/hostname").ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// `folder` with the home folder written as `~`.
pub fn tilde(folder: &str) -> String {
    match dirs_home() {
        Some(home) => match folder.strip_prefix(&home) {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("~{rest}"),
            _ => folder.to_owned(),
        },
        None => folder.to_owned(),
    }
}

fn dirs_home() -> Option<String> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| h.to_string_lossy().into_owned())
}

/// "N Locations" (a Location is a Volume or a Remote, as in the rail).
pub fn locations_phrase(locations: &[Location]) -> String {
    let count: usize = locations.iter().map(|l| l.members).sum();
    format!("{count} {}", if count == 1 { "Location" } else { "Locations" })
}

/// The headless scene's reading at `now`: a local Volume with every part of its bar, and a
/// Remote with a 60-character name (#28).
pub fn scene(now: i64) -> Overview {
    const GB: u64 = 1 << 30;
    let disk = [180, 140, 60, 40, 30, 25, 12, 8].map(|g: u64| g * GB);
    let remote = [0, 2, 0, 0, 0, 6, 0, 1].map(|g: u64| g * GB);
    let capacity = Capacity {
        total: 1000 * GB,
        free: 420 * GB,
    };
    let local = Location {
        identity: "uuid-data".into(),
        name: "Data".into(),
        kind: Kind::Volume,
        online: true,
        last_synced: Some(now - 240),
        indexed: disk.iter().sum(),
        capacity: Some(capacity),
        syncing: false,
        members: 1,
        lane: Lane::new(disk, Some(capacity)),
    };
    let far = Location {
        identity: "sftp://backup".into(),
        name: "Backups on the office file server behind the second firewall".into(),
        kind: Kind::Remote,
        online: true,
        last_synced: Some(now - 7200),
        indexed: remote.iter().sum(),
        capacity: None,
        syncing: false,
        members: 1,
        lane: Lane::new(remote, None),
    };
    let entry = |path: &str| Selection {
        kind: "Entry",
        id: path.into(),
        name: Path::new(path)
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
    };
    let file = |name: &str, category, size: u64, ago: i64| File {
        name: name.into(),
        folder: "~/Videos".into(),
        place: "Data".into(),
        category,
        size,
        modified: (now - ago) * 1_000_000_000,
        select: entry(&format!("/home/me/Videos/{name}")),
    };
    let line = |question, severity: Option<f32>, text: &str| Line {
        answer: Answer {
            question,
            severity,
            text: text.into(),
            inspect: None,
        },
        follow: None,
    };
    let mut categories = [0; 8];
    for (sum, (a, b)) in categories.iter_mut().zip(disk.iter().zip(remote)) {
        *sum = a + b;
    }
    use ve_core::Category::*;
    Overview {
        read: true,
        indexed: categories.iter().sum(),
        entries: 2_468_013,
        categories,
        answers: vec![
            line(
                Question::Disk,
                Some(0.58),
                "Data is 58% full · 3.20 GB can be cleaned up across 14 Cleanables",
            ),
            line(
                Question::Slowing,
                Some(0.31),
                "CPU 31% busy, memory 24% taken in the last hour · firefox the busiest process at 12% CPU",
            ),
            line(Question::Talking, None, "not recorded"),
        ],
        finding: Finding::Found(Cleanable {
            reclaim: 3_435_973_837,
            count: 14,
            admin: 0,
        }),
        trash: Some((734_003_200, 12)),
        host: Some("workstation".into()),
        largest: vec![
            file("holiday-2024.mkv", Video, 42 * GB, 86_400 * 30),
            file("raw-footage.mov", Video, 18 * GB, 86_400 * 3),
        ],
        owners: vec![Owner {
            name: "Steam".into(),
            kind: "Program",
            size: 96 * GB,
            select: entry("/home/me/.local/share/Steam"),
        }],
        recent: vec![file("cut-3.mkv", Video, 2 * GB, 600)],
        recent_error: None,
        recent_query: String::new(),
        recent_default: true,
        locations: vec![local, far],
        now,
    }
}

/// The page an answer's question opens.
pub fn page_of(question: Question) -> ve_engine::ui::Page {
    use ve_engine::ui::Page;
    match question {
        Question::Disk => Page::Browse,
        Question::Slowing => Page::Performance,
        Question::Talking => Page::Network,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lane_splits_the_capacity_into_categories_unindexed_space_and_free() {
        let mut cats = [0u64; 8];
        cats[0] = 300;
        cats[3] = 100;
        let lane = Lane::new(cats, Some(Capacity { total: 1000, free: 500 }));
        assert_eq!((lane.unindexed, lane.free), (100, 500));
        assert_eq!(lane.total(), 1000);
        // More free than the Entries leave: no Unindexed Space.
        let lane = Lane::new(cats, Some(Capacity { total: 1000, free: 700 }));
        assert_eq!((lane.unindexed, lane.free), (0, 600));
        // More indexed than the capacity: the Categories scale to fit.
        let lane = Lane::new(cats, Some(Capacity { total: 200, free: 0 }));
        assert_eq!((lane.total(), lane.free), (200, 0));
        assert_eq!(Lane::new(cats, None).total(), 400);
    }
}
