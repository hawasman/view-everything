//! What the Cleaner page shows, read off the UI thread: the Cleaner's latest Cleanables
//! (`ve_engine::cleaner`, #77), whether it is looking, the Tasks of a look and of a Clean, and
//! the Category breakdown of every Cleanable. Also the table's rows over one tab's Cleanables.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rune::AppHandle;
use ve_core::{Category, CategoryMap, Totals};
use ve_engine::Engine;
use ve_engine::cleaner::rules::{Cleanable, Group, Rules, admin_command};
use ve_engine::cleaner::{self, Ages};
use ve_engine::format::size;
use ve_engine::tasks::TaskKind;
use ve_engine::ui::{Page, Selection};

use crate::state::State;
use crate::table::Rows;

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

/// The table's columns: whether it is in the Cleanup Plan, the path, the rule, the size.
pub const COLUMNS: &[crate::table::Column] = &[
    crate::table::Column {
        title: "Plan",
        width: Some(44.0),
        end: false,
        bar: false,
    },
    crate::table::Column {
        title: "Cleanable",
        width: None,
        end: false,
        bar: false,
    },
    crate::table::Column {
        title: "Cleanup Rule",
        width: Some(260.0),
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

/// One tab's Cleanables as table rows. Row `id` is `items[at[id]]`; `ticked[id]` is whether it
/// is in the Cleanup Plan, flipped by the page as the user ticks.
pub struct CleanRows {
    pub items: Arc<Vec<Cleanable>>,
    pub at: Vec<usize>,
    pub ticked: Vec<AtomicBool>,
    pub admin: bool,
    largest: u64,
}

impl CleanRows {
    pub fn new(items: Arc<Vec<Cleanable>>, at: Vec<usize>, ticked: impl Fn(&Cleanable) -> bool, admin: bool) -> CleanRows {
        let largest = at.iter().map(|&i| items[i].on_disk).max().unwrap_or(0);
        let ticked = at.iter().map(|&i| AtomicBool::new(ticked(&items[i]))).collect();
        CleanRows {
            items,
            at,
            ticked,
            admin,
            largest,
        }
    }

    pub fn get(&self, id: u32) -> &Cleanable {
        &self.items[self.at[id as usize]]
    }

    pub fn is_ticked(&self, id: u32) -> bool {
        self.ticked[id as usize].load(Ordering::Relaxed)
    }

    pub fn set_ticked(&self, id: u32, on: bool) {
        self.ticked[id as usize].store(on, Ordering::Relaxed);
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
        self.at.len()
    }

    fn cell(&self, id: u32, col: usize) -> Cow<'_, str> {
        let c = self.get(id);
        match col {
            0 if self.admin && c.rule.is_command() => Cow::Borrowed("–"),
            0 => Cow::Borrowed(if self.is_ticked(id) { "✓" } else { "" }),
            1 => Cow::Owned(c.path.display().to_string()),
            2 if self.admin && c.rule.is_command() => Cow::Owned(format!(
                "{}: a command rule is not run with admin rights; run it yourself",
                c.rule.name
            )),
            2 if self.admin => Cow::Owned(format!("{}: {}", c.rule.name, admin_command(std::slice::from_ref(&c.path)))),
            2 => Cow::Owned(by(c)),
            _ if c.rule.is_command() => Cow::Owned(format!("~{}", size(c.on_disk))),
            _ => Cow::Owned(size(c.on_disk)),
        }
    }

    fn bar(&self, id: u32) -> f32 {
        if self.largest == 0 {
            return 0.0;
        }
        (self.get(id).on_disk as f64 / self.largest as f64) as f32
    }

    fn sorted(&self, col: usize, descending: bool) -> Vec<u32> {
        let mut ids: Vec<u32> = (0..self.at.len() as u32).collect();
        match col {
            0 => ids.sort_by_key(|&id| self.is_ticked(id)),
            1 => ids.sort_by(|&a, &b| self.get(a).path.cmp(&self.get(b).path)),
            2 => ids.sort_by(|&a, &b| self.get(a).rule.name.cmp(&self.get(b).rule.name)),
            _ => ids.sort_by_key(|&id| self.get(id).on_disk),
        }
        if descending {
            ids.reverse();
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
}
