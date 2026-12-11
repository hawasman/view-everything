//! What the Cleaner page shows, read off the UI thread: the Cleaner's latest Cleanables
//! (`ve_engine::cleaner`, #77), whether it is looking, the Tasks of a look and of a Clean, and
//! the Category breakdown of every Cleanable. Also the table's rows over one tab's Cleanables.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rune::AppHandle;
use ve_core::{Category, CategoryMap, Totals};
use ve_engine::Engine;
use ve_engine::cleaner::rules::{self, Cleanable, Group, Rules, admin_command};
use ve_engine::cleaner::{self, Ages};
use ve_engine::format::size;
use ve_engine::tasks::TaskKind;
use ve_engine::ui::{Page, Selection};

use crate::state::State;
use crate::table::{Lead, Rows};

/// How often the reader looks at the Cleaner.
const TICK: Duration = Duration::from_millis(300);

/// A Task's progress: done, and of how many when known.
pub type Progress = (u64, Option<u64>);

/// One reading of the Cleaner.
#[derive(Clone, Default)]
pub struct Look {
    /// The user's own Cleanables: what a normal Clean may remove.
    pub own: Arc<Vec<Cleanable>>,
    /// The ones only Clean as admin removes.
    pub admin: Arc<Vec<Cleanable>>,
    /// `Found::version`: bumped each time a look's answer replaces the Cleanables.
    pub version: u64,
    pub looking: bool,
    /// The user cancelled the last look.
    pub paused: bool,
    /// The running look is measuring what it found rather than checking Entries.
    pub sizing: bool,
    /// The look's Task, while it runs.
    pub search: Option<Progress>,
    /// A Clean's Task, while it runs.
    pub clean: Option<Progress>,
    pub ages: Ages,
    pub rules: Arc<Rules>,
    /// Every Cleanable by Category, largest first, and their total On-disk Size.
    pub breakdown: Arc<(Vec<Share>, u64)>,
}

/// The Cleanables and their breakdown change only with `version` (`Found::version` is bumped each
/// time a look replaces them), so they are compared by it.
impl PartialEq for Look {
    fn eq(&self, o: &Look) -> bool {
        self.version == o.version
            && self.looking == o.looking
            && self.paused == o.paused
            && self.sizing == o.sizing
            && self.search == o.search
            && self.clean == o.clean
            && self.ages == o.ages
            && Arc::ptr_eq(&self.rules, &o.rules)
    }
}

/// One Category's part of a breakdown.
#[derive(Clone, Debug, PartialEq)]
pub struct Share {
    pub category: Category,
    pub on_disk: u64,
    pub files: u64,
}

/// Starts the reader: a thread that hands the window each changed [`Look`].
pub fn start(engine: Arc<Engine>, app: AppHandle<State>) {
    let handle = app.clone();
    app.update(move |s, _| s.cleaner.handle = Some(handle));
    std::thread::Builder::new()
        .name("ve-ui cleaner".into())
        .spawn(move || {
            let categories = ve_ui_model::settings::load_categories().unwrap_or_else(|_| CategoryMap::builtin());
            let mut shown = Look::default();
            loop {
                let next = read(&engine, &categories, &shown);
                if next != shown {
                    shown = next.clone();
                    app.update_if(move |s, tx| {
                        super::take(s, next, tx);
                        s.page == Page::Cleaner
                    });
                }
                std::thread::sleep(TICK);
            }
        })
        .expect("spawning the Cleaner's reader");
}

/// Reads the Cleaner now, asking it to look again when the Index or the rules changed. The
/// breakdown is summed again only for new Cleanables.
fn read(engine: &Engine, categories: &CategoryMap, last: &Look) -> Look {
    let shared = &engine.shared;
    cleaner::refresh(shared);
    let found = shared.cleaner.found();
    let running = shared.tasks.running();
    let progress = |kind| running.iter().find(|t| t.kind == kind).map(|t| (t.done, t.total));
    let breakdown = if found.version == last.version && last.version != 0 {
        last.breakdown.clone()
    } else {
        Arc::new(breakdown(found.own.iter().chain(found.admin.iter()), categories))
    };
    Look {
        own: found.own,
        admin: found.admin,
        version: found.version,
        looking: shared.cleaner.looking(),
        paused: shared.cleaner.paused(),
        sizing: shared.cleaner.sizing(),
        search: progress(TaskKind::CleanerSearch),
        clean: progress(TaskKind::Clean),
        ages: shared.cleaner.ages(),
        rules: shared.cleaner.rules(),
        breakdown,
    }
}

/// What `items` hold by Category, largest first, and their total On-disk Size.
pub fn breakdown<'a>(items: impl Iterator<Item = &'a Cleanable>, map: &CategoryMap) -> (Vec<Share>, u64) {
    let mut by_ext: HashMap<&str, Totals> = HashMap::new();
    for (ext, totals) in items.flat_map(|c| &c.exts) {
        by_ext.entry(ext).or_default().add(*totals);
    }
    let mut by_category: HashMap<Category, Totals> = HashMap::new();
    for (ext, totals) in by_ext {
        by_category.entry(map.of_extension(ext)).or_default().add(totals);
    }
    let mut rows: Vec<Share> = by_category
        .into_iter()
        .map(|(category, t)| Share {
            category,
            on_disk: t.on_disk,
            files: t.files,
        })
        .collect();
    rows.sort_unstable_by_key(|r| (std::cmp::Reverse(r.on_disk), r.category as u8));
    let whole = rows.iter().map(|r| r.on_disk).sum();
    (rows, whole)
}

/// What a list shows: one group of the user's own Cleanables, or the admin-only ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Group(Group),
    Admin,
}

impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Tab::Group(g) => g.title(),
            Tab::Admin => "Admin only",
        }
    }
}

/// The table's columns: the Cleanable (its Plan row opens to the steps of Clean), whether it is
/// in the Cleanup Plan, when it was last used, the rule, the size.
pub const COLUMNS: &[crate::table::Column] = &[
    crate::table::Column {
        title: "Cleanable",
        width: None,
        end: false,
        bar: false,
    },
    crate::table::Column {
        title: "Plan",
        width: Some(44.0),
        end: false,
        bar: false,
    },
    crate::table::Column {
        title: "Last used",
        width: Some(190.0),
        end: false,
        bar: false,
    },
    crate::table::Column {
        title: "Cleanup Rule",
        width: Some(180.0),
        end: false,
        bar: false,
    },
    crate::table::Column {
        title: "On disk",
        width: Some(120.0),
        end: true,
        bar: true,
    },
];

/// The On disk column, by which each tab is listed first.
pub const SIZE_COL: usize = 4;

const NANOS_PER_DAY: i64 = 86_400 * 1_000_000_000;

/// What Clean does with `c` (the admin step with `admin`), line by line: the same
/// `cleaner::plan` the Clean runs, as `rules::steps` words it.
pub fn steps_of(c: &Cleanable, admin: bool, ages: Ages, now: i64) -> Vec<String> {
    if admin && c.rule.is_command() {
        return vec![format!(
            "Not run: a command rule is not run with admin rights; run {} yourself",
            c.rule.argv_text()
        )];
    }
    let planned = if admin {
        (c.rule.clone(), c.path.clone(), None)
    } else {
        cleaner::plan([c], ages, now).remove(0)
    };
    rules::steps(&planned, admin)
}

/// When `c` was last used, as of `now`, with the "recently used" mark.
pub fn last_used(c: &Cleanable, now: i64) -> String {
    let at = c.last_used();
    if at <= 0 {
        return "Unknown".to_owned();
    }
    let days = now.saturating_sub(at).max(0) / NANOS_PER_DAY;
    let when = match days {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        2..60 => format!("{days} days ago"),
        _ => format!("{} months ago", days / 30),
    };
    if c.recently_used(now) {
        format!("{when} · recently used")
    } else {
        when
    }
}

/// One row: a Cleanable (its position in `at`), or one step of what Clean does with it.
enum Line {
    Item(u32),
    Step(u32, String),
}

/// One tab's Cleanables as table rows, each open one followed by its steps. `ticked[i]` is
/// whether `items[at[i]]` is in the Cleanup Plan, flipped by the page as the user ticks.
pub struct CleanRows {
    pub items: Arc<Vec<Cleanable>>,
    pub at: Vec<usize>,
    lines: Vec<Line>,
    /// The line of each item, by position in `at`.
    line_of: Vec<u32>,
    ticked: Vec<AtomicBool>,
    pub admin: bool,
    largest: u64,
    now: i64,
}

impl CleanRows {
    /// `ticked` and `open` say which are in the Plan and which show their steps.
    pub fn new(
        items: Arc<Vec<Cleanable>>,
        at: Vec<usize>,
        ticked: impl Fn(&Cleanable) -> bool,
        open: impl Fn(&Cleanable) -> bool,
        admin: bool,
        ages: Ages,
        now: i64,
    ) -> CleanRows {
        let largest = at.iter().map(|&i| items[i].on_disk).max().unwrap_or(0);
        let ticked = at.iter().map(|&i| AtomicBool::new(ticked(&items[i]))).collect();
        let (mut lines, mut line_of) = (Vec::new(), Vec::with_capacity(at.len()));
        for (pos, &i) in at.iter().enumerate() {
            line_of.push(lines.len() as u32);
            lines.push(Line::Item(pos as u32));
            if open(&items[i]) {
                let steps = steps_of(&items[i], admin, ages, now);
                lines.extend(steps.into_iter().map(|s| Line::Step(pos as u32, s)));
            }
        }
        CleanRows {
            items,
            at,
            lines,
            line_of,
            ticked,
            admin,
            largest,
            now,
        }
    }

    /// The position in `at` of the Cleanable row `id` is or is a step of.
    fn pos(&self, id: u32) -> usize {
        match self.lines[id as usize] {
            Line::Item(pos) | Line::Step(pos, _) => pos as usize,
        }
    }

    /// The Cleanable row `id` shows, or the one whose step it is.
    pub fn get(&self, id: u32) -> &Cleanable {
        &self.items[self.at[self.pos(id)]]
    }

    /// The rows that are Cleanables, not steps.
    pub fn item_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.line_of.iter().copied()
    }

    /// The steps row `id` shows, when it is one.
    pub fn step(&self, id: u32) -> Option<&str> {
        match &self.lines[id as usize] {
            Line::Step(_, s) => Some(s),
            Line::Item(_) => None,
        }
    }

    pub fn is_ticked(&self, id: u32) -> bool {
        self.ticked[self.pos(id)].load(Ordering::Relaxed)
    }

    pub fn set_ticked(&self, id: u32, on: bool) {
        self.ticked[self.pos(id)].store(on, Ordering::Relaxed);
    }
}

/// What the Cleanup Rule column says of `c`: the rule, and the command it runs.
pub fn by(c: &Cleanable) -> String {
    if c.rule.is_command() {
        format!("{}: runs {}", c.rule.name, c.rule.argv_text())
    } else {
        c.rule.name.clone()
    }
}

impl Rows for CleanRows {
    fn len(&self) -> usize {
        self.lines.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        if let Some(step) = self.step(id) {
            return Cow::Borrowed(if col == 0 { step } else { "" });
        }
        let c = self.get(id);
        match col {
            0 => Cow::Owned(c.path.display().to_string()),
            1 if self.admin && c.rule.is_command() => Cow::Borrowed("–"),
            1 => Cow::Borrowed(if self.is_ticked(id) { "✓" } else { "" }),
            2 => Cow::Owned(last_used(c, self.now)),
            3 if self.admin && c.rule.is_command() => Cow::Owned(format!(
                "{}: a command rule is not run with admin rights; run it yourself",
                c.rule.name
            )),
            3 if self.admin => Cow::Owned(format!("{}: {}", c.rule.name, admin_command(std::slice::from_ref(&c.path)))),
            3 => Cow::Owned(by(c)),
            _ if c.rule.is_command() => Cow::Owned(format!("~{}", size(c.on_disk))),
            _ => Cow::Owned(size(c.on_disk)),
        }
    }

    fn bar(&self, id: u32) -> f32 {
        if self.largest == 0 || self.step(id).is_some() {
            return 0.0;
        }
        (self.get(id).on_disk as f64 / self.largest as f64) as f32
    }

    /// The Cleanables in order, each followed by its steps as they were.
    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let mut items: Vec<u32> = self.item_ids().collect();
        match col {
            0 => items.sort_by(|&a, &b| self.get(a).path.cmp(&self.get(b).path)),
            1 => items.sort_by_key(|&id| self.is_ticked(id)),
            2 => items.sort_by_key(|&id| self.get(id).last_used()),
            3 => items.sort_by(|&a, &b| self.get(a).rule.name.cmp(&self.get(b).rule.name)),
            _ => items.sort_by_key(|&id| self.get(id).on_disk),
        }
        if descending {
            items.reverse();
        }
        let mut ids = Vec::with_capacity(self.lines.len());
        for id in items {
            ids.push(id);
            let steps = (id + 1..self.lines.len() as u32).take_while(|&s| self.step(s).is_some());
            ids.extend(steps);
        }
        ids
    }

    fn inspect(&self, id: u32) -> Selection {
        Selection {
            kind: "Entry",
            id: self.get(id).path.display().to_string(),
            name: String::new(),
        }
    }

    fn lead(&self, id: u32) -> Option<Lead> {
        Some(match self.lines[id as usize] {
            Line::Item(pos) => Lead {
                depth: 0,
                open: Some(self.line_of.get(pos as usize + 1).map_or(self.lines.len() as u32, |&n| n) > id + 1),
            },
            Line::Step(..) => Lead { depth: 1, open: None },
        })
    }

    /// A step reads in full: the whole path or the exact command, wrapped (#153).
    fn wraps(&self, id: u32) -> bool {
        self.step(id).is_some()
    }

    /// A Cleanable by its key, a step by its Cleanable and place: an open row keeps its
    /// selection and place.
    fn same(&self, id: u32) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let c = self.get(id);
        (&c.rule.name, &c.path).hash(&mut h);
        let step = match self.lines[id as usize] {
            Line::Item(_) => 0,
            Line::Step(pos, _) => 1 + id - self.line_of[pos as usize],
        };
        step.hash(&mut h);
        h.finish()
    }
}
