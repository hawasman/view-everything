//! The Overview: three answers first (what is filling the disk, slowing the machine, talking on
//! the network), most severe first, then the Index at a glance: Indexed, Cleanable, Trash and
//! Last Synced; each Location's bar split into Categories, Unindexed Space and Free; the
//! Categories; the Largest Owners; Largest files and Recently modified. It ignores the Query.
//! What it shows is read off the UI thread ([`model`]).

use std::sync::Arc;

use rune::{Cx, El, TextEdit, Tx, col, el, row, text, text_input};
use ve_core::Category;
use ve_engine::format::{count, size};
use ve_engine::ui::{Command, Page, Selection};
use ve_ui_model::dashboard_summary::{RANKING_RULE, ago, oldest, percent};

use super::PageDef;
use crate::commands;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind as Button, caption};

mod model;

pub use model::start;
use model::{File, Finding, Kind, Location, Overview};

pub const PAGE: PageDef = PageDef {
    page: Page::Overview,
    title: "Overview",
    rail: None,
    group: None,
    has_query: false,
    foot: false,
    shown: super::always,
    view,
    lane: None,
    facts: None,
    inspector_body: None,
};

/// Rows of Largest files, Recently modified and Largest Owners.
const FILE_ROWS: usize = 5;
/// A Location bar's segments narrower than this share of the whole are left out.
const SLIVER: f64 = 0.001;
/// The Locations panel's right-hand columns: figures and Last Synced. Fixed, so a long name
/// truncates and never pushes them or the bars (#28).
const FIGURES_W: f32 = 150.0;
const SYNCED_W: f32 = 110.0;
/// A bar's height and a swatch's side.
const BAR_H: f32 = 6.0;
const LANE_H: f32 = 12.0;
const SWATCH: f32 = 10.0;

/// The Overview's part of the window's state.
#[derive(Default)]
pub struct OverviewState {
    /// The newest reading.
    pub data: Arc<Overview>,
    /// The Recently modified Query being edited.
    pub editing: Option<TextEdit>,
    /// Why the last save of that Query failed.
    pub save_error: Option<String>,
}

fn view(s: &State, _: &mut Cx<State>, p: &Palette) -> El {
    let o = &*s.overview.data;
    col()
        .key("page/overview")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec::default())
        .gap(theme::GAP)
        .child(head(o, p))
        .children(s.live_held.then(|| live_held(p)))
        .child(answers(o, p))
        .child(kpis(o, p))
        .child(
            row()
                .key("overview/middle")
                .w_full()
                .gap(theme::GAP)
                .items_start()
                // Largest Owners sits under Locations, in the height Categories takes.
                .child(
                    col()
                        .grow(9.0)
                        .min_w(0.0)
                        .gap(theme::GAP)
                        .child(locations(o, p))
                        .children(owners(o, p)),
                )
                .child(categories(o, p)),
        )
        .child(
            row()
                .key("overview/files")
                .w_full()
                .gap(theme::GAP)
                .items_start()
                .child(largest(o, p))
                .child(recent(s, o, p)),
        )
}

/// Live updates held back at a login start (Linux: the helper would ask for a password at login),
/// with Start, as the tray offers.
fn live_held(p: &Palette) -> El {
    card("overview/live-held", p).child(
        row()
            .w_full()
            .gap(theme::GAP)
            .center_y()
            .child(
                text("Live updates have not started: a login start leaves them off, to spare you the password prompt. Until then, changes are found when a Volume is synced.")
                    .font(theme::BODY)
                    .color(p.text)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(widgets::button(
                "overview/live-held/start",
                "Start",
                Button::Secondary,
                false,
                p,
                |s: &mut State, _| crate::host::start_live(s),
            )),
    )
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

/// A panel's heading with a caption at its right.
fn heading(words: &str, aside: El, p: &Palette) -> El {
    row()
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(section(words, p))
        .child(el().grow(1.0))
        .child(aside)
}

/// A clickable row of a list: a rule above all but the first, a hover fill.
fn list_row(key: String, first: bool, p: &Palette) -> El {
    let r = row()
        .key(key)
        .role("button")
        .w_full()
        .min_h(theme::ROW_H)
        .gap(theme::GAP)
        .center_y()
        .hover(p.raised);
    if first { r } else { r.border_sides([1.0, 0.0, 0.0, 0.0], p.rule) }
}

/// A Category's (or any one colour's) square.
fn swatch(color: rune::Color) -> El {
    el().size(SWATCH, SWATCH).radius(theme::RADIUS_CHIP / 2.0).fill(color)
}

/// A thin bar filled to `share` (0 to 1) in `color` over the free track.
fn share_bar(share: f64, color: rune::Color, p: &Palette) -> El {
    row()
        .h(BAR_H)
        .radius(BAR_H / 2.0)
        .fill(p.free)
        .clip_x()
        .child(el().h_full().w_frac(share.clamp(0.0, 1.0) as f32).fill(color))
}

/// A fixed-width cell with its text at the right.
fn right(width: f32, words: &str, ink: rune::Color, font: rune::tok::TextStyle) -> El {
    row().w(width).justify_end().child(text(words).font(font).color(ink).nowrap())
}

/// Shows `selection` in the Inspector, on this page.
fn inspect(selection: Selection) -> impl Fn(&mut State) + 'static {
    move |s: &mut State| s.selection = Some(selection.clone())
}

/// Opens Browse with `query`.
fn explore(query: String) -> impl Fn(&mut State) + 'static {
    move |s: &mut State| {
        let _ = commands::run(s, Command::Query(query.clone()));
    }
}

/// The title, the machine and the Index's age; Open Cleaner when the Cleaner found something.
fn head(o: &Overview, p: &Palette) -> El {
    let oldest = oldest(&o.locations.iter().map(|l| l.last_synced).collect::<Vec<_>>()).map(|i| &o.locations[i]);
    let synced = oldest.map(|l| match l.last_synced {
        Some(at) => format!("Index last synced {}", ago(o.now, at)),
        None => format!("{} has not finished its first sync", l.name),
    });
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        other => other,
    };
    let facts = o
        .host
        .iter()
        .cloned()
        .chain([os.to_owned()])
        .chain(synced)
        .collect::<Vec<_>>()
        .join(" · ");
    let mut head = row().key("overview/head").w_full().gap(theme::GAP).items_start().child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(theme::TIGHT)
            .child(widgets::page_title("Overview", p))
            .child(caption(&facts, p).key("overview/facts").truncate()),
    );
    if matches!(o.finding, Finding::Found(_)) {
        head = head.child(widgets::button(
            "overview/open-cleaner",
            "Open Cleaner",
            Button::Primary,
            false,
            p,
            |s: &mut State, _: &mut Tx| commands::open(s, Page::Cleaner),
        ));
    }
    head
}

/// The three answers, most severe first: the question, the answer, how severe as a bar (— when
/// nothing was recorded) and the page a press opens, then the ranking rule.
fn answers(o: &Overview, p: &Palette) -> El {
    let mut panel = card("overview/answers", p).child(section("What needs attention", p));
    let mut rows = col().w_full();
    for (ix, line) in o.answers.iter().enumerate() {
        let answer = &line.answer;
        let module = answer.question.module();
        let severity = match answer.severity {
            Some(share) => row()
                .w(104.0)
                .gap(theme::INNER)
                .center_y()
                .child(share_bar(share as f64, p.accent, p).w(60.0))
                .child(right(36.0, &percent(share), p.text, theme::BODY)),
            None => right(104.0, "—", p.muted, theme::BODY),
        };
        let mut what = row().grow(1.0).min_w(0.0).gap(theme::INNER).center_y();
        if matches!(o.finding, Finding::Looking) && answer.question == ve_ui_model::dashboard_summary::Question::Disk {
            what = what.child(widgets::dot(p.accent));
        }
        let what = what.child(text(answer.text.as_str()).font(theme::BODY).color(p.text).wrap().grow(1.0).shrink());
        let (page, follow) = (model::page_of(answer.question), line.follow.clone());
        rows = rows.child(
            list_row(format!("overview/answer/{ix}"), ix == 0, p)
                .label(format!("{}: {}", answer.question.title(), answer.text))
                .py(theme::INNER)
                .on_press(move |s: &mut State| match follow.clone() {
                    Some(selection) => commands::show(s, page, selection),
                    None => commands::open(s, page),
                })
                .child(text(answer.question.title()).font(theme::BODY).color(p.muted).nowrap().w(170.0))
                .child(what)
                .child(severity)
                // The whole row follows the answer; the link names where to.
                .child(right(84.0, module, p.text, theme::BODY_STRONG)),
        );
    }
    panel = panel.child(rows);
    panel.child(caption(RANKING_RULE, p).wrap())
}

/// Indexed, Cleanable, Trash and Last synced: label, figure, what it counts.
fn kpis(o: &Overview, p: &Palette) -> El {
    let dash = || "—".to_owned();
    let indexed = if o.read {
        (
            size(o.indexed),
            format!("{} Entries · {}", count(o.entries), model::locations_phrase(&o.locations)),
        )
    } else {
        (dash(), "not read yet".to_owned())
    };
    let cleanable = match o.finding {
        Finding::NotYet | Finding::Looking => (dash(), "not looked yet".to_owned()),
        Finding::Found(c) => (
            size(c.reclaim),
            format!("{} Cleanable{}", count(c.count as u64), if c.count == 1 { "" } else { "s" }),
        ),
        Finding::Nothing => (size(0), "nothing found".to_owned()),
    };
    let trash = match o.trash {
        Some((bytes, items)) => (size(bytes), format!("{} item{}", count(items), if items == 1 { "" } else { "s" })),
        None => (dash(), String::new()),
    };
    let oldest = oldest(&o.locations.iter().map(|l| l.last_synced).collect::<Vec<_>>()).map(|i| &o.locations[i]);
    let last = match oldest {
        Some(l) => match l.last_synced {
            Some(at) => (
                ago(o.now, at),
                match o.locations.iter().find(|l| l.syncing) {
                    Some(busy) => format!("{} syncing", busy.name),
                    None => l.name.clone(),
                },
            ),
            None => (dash(), format!("{} has not finished its first sync", l.name)),
        },
        None => (dash(), "no Locations yet".to_owned()),
    };
    let mut strip = row().key("overview/kpis").w_full().gap(theme::GAP);
    for (label, (figure, note)) in [
        ("Indexed", indexed),
        ("Cleanable", cleanable),
        ("Trash", trash),
        ("Last synced", last),
    ] {
        strip = strip.child(
            card(&format!("overview/kpi/{label}"), p)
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

/// The Locations: the capacity in all, the legend, then one lane per Location.
fn locations(o: &Overview, p: &Palette) -> El {
    let capacity: u64 = o.locations.iter().filter_map(|l| l.capacity).map(|c| c.total).sum();
    let free: u64 = o.locations.iter().filter_map(|l| l.capacity).map(|c| c.free).sum();
    let aside = if capacity > 0 {
        caption(&format!("{} capacity · {} free", size(capacity), size(free)), p)
    } else {
        el()
    };
    let mut legend = row().key("overview/legend").w_full().flex_wrap().gap(theme::GAP);
    let item = |color: rune::Color, words: &str, outlined: bool| {
        let mark = if outlined {
            swatch(color).border(1.0, p.border)
        } else {
            swatch(color)
        };
        row().gap(theme::INNER).center_y().child(mark).child(caption(words, p))
    };
    for category in Category::ALL {
        legend = legend.child(item(p.category(category), category.name(), false));
    }
    legend = legend
        .child(item(p.unindexed, "Unindexed Space", false))
        .child(item(p.free, "Free", true));
    let mut lanes = col().key("overview/lanes").w_full();
    for (ix, l) in o.locations.iter().enumerate() {
        lanes = lanes.child(lane(ix, l, o.now, p));
    }
    if o.locations.is_empty() {
        lanes = lanes.child(caption("No Locations are indexed yet. Add one in Settings.", p).py(theme::GAP));
    }
    card("overview/locations", p)
        .w_full()
        .child(heading("Locations", aside, p))
        .child(legend)
        .child(lanes)
}

/// One Location: who, a capacity bar split into Categories, Unindexed Space and Free, its
/// figures and when it was last synced. A press shows it in the Inspector.
fn lane(ix: usize, l: &Location, now: i64, p: &Palette) -> El {
    let total = l.lane.total().max(1) as f64;
    let share = |bytes: u64| bytes as f64 / total;
    let segment = |key: String, bytes: u64, color: rune::Color, tip: String| {
        el().key(key).h_full().min_w(0.0).grow(share(bytes) as f32).fill(color).help(tip)
    };
    let mut bar = row()
        .key(format!("overview/lane/{ix}/bar"))
        .w_full()
        .h(LANE_H)
        .gap(1.0)
        .radius(theme::RADIUS_CHIP)
        .fill(p.free)
        .clip_x();
    if !l.online {
        bar = bar.opacity(0.6);
    }
    for category in Category::ALL {
        let bytes = l.lane.categories[category as usize];
        if share(bytes) >= SLIVER {
            bar = bar.child(segment(
                format!("overview/lane/{ix}/{}", category.name()),
                bytes,
                p.category(category),
                format!("{} {}", category.name(), size(bytes)),
            ));
        }
    }
    if share(l.lane.unindexed) >= SLIVER {
        // Rune draws no fill pattern, so Unindexed Space is a flat tone rather than a hatching;
        // the legend shows the same tone.
        bar = bar.child(segment(
            format!("overview/lane/{ix}/unindexed"),
            l.lane.unindexed,
            p.unindexed,
            format!("Unindexed Space {}", size(l.lane.unindexed)),
        ));
    }
    if l.lane.free > 0 {
        // The track shows through as Free.
        bar = bar.child(
            el().key(format!("overview/lane/{ix}/free"))
                .h_full()
                .min_w(0.0)
                .grow(share(l.lane.free) as f32)
                .help(format!("Free {}", size(l.lane.free))),
        );
    }

    let mut tags = row().gap(theme::INNER).center_y();
    match l.kind {
        Kind::Remote => tags = tags.child(widgets::tag(&format!("overview/lane/{ix}/remote"), "Remote", p)),
        Kind::Network => tags = tags.child(widgets::tag(&format!("overview/lane/{ix}/network"), "Network", p)),
        Kind::Volume => {}
    }
    if !l.online {
        tags = tags.child(text("Offline").font(theme::SMALL).color(p.warning));
    }
    let who = row()
        .key(format!("overview/lane/{ix}/who"))
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(theme::INNER)
        .center_y()
        .child(
            text(l.name.as_str())
                .key(format!("overview/lane/{ix}/name"))
                .font(theme::BODY_STRONG)
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(tags);
    let figures = match l.capacity {
        Some(c) => format!("{} used of {}", size(c.total.saturating_sub(c.free)), size(c.total)),
        None => format!("{} indexed", size(l.indexed)),
    };
    let (synced, ink) = if l.syncing {
        ("Syncing".to_owned(), p.text)
    } else {
        let words = match (l.last_synced, l.online) {
            (Some(at), true) => ago(now, at),
            (Some(at), false) => format!("Last seen {}", ago(now, at)),
            (None, _) => "Never".to_owned(),
        };
        (words, p.muted)
    };
    let select = Selection {
        kind: "Location",
        id: l.identity.clone(),
        name: l.name.clone(),
    };
    let mut lane = col()
        .key(format!("overview/lane/{ix}"))
        .role("button")
        .label(l.name.as_str())
        .w_full()
        .py(theme::GAP)
        .gap(theme::INNER)
        .hover(p.raised)
        .on_press(inspect(select))
        .child(
            row()
                .w_full()
                .gap(theme::GAP)
                .center_y()
                .child(who)
                .child(right(FIGURES_W, &figures, p.muted, theme::SMALL).key(format!("overview/lane/{ix}/figures")))
                .child(right(SYNCED_W, &synced, ink, theme::SMALL)),
        )
        .child(bar);
    if ix > 0 {
        lane = lane.border_sides([1.0, 0.0, 0.0, 0.0], p.rule);
    }
    lane
}

/// The eight Categories: swatch, name, bar, size, share of the Index. A press opens Browse with
/// the Category's Query.
fn categories(o: &Overview, p: &Palette) -> El {
    let whole = o.indexed;
    let mut rows: Vec<(Category, Option<u64>)> = Category::ALL
        .iter()
        .map(|&c| (c, o.read.then_some(o.categories[c as usize])))
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.1.unwrap_or(0)));
    let mut list = col().w_full();
    for (ix, (category, bytes)) in rows.into_iter().enumerate() {
        let share = bytes.filter(|_| whole > 0).map(|b| b as f64 / whole as f64);
        let name = category.name();
        list = list.child(
            list_row(format!("overview/category/{name}"), ix == 0, p)
                .label(name)
                .on_press(explore(format!("type:{}", name.to_lowercase())))
                .child(swatch(p.category(category)))
                .child(text(name).font(theme::BODY).color(p.text).truncate().w(76.0))
                .child(share_bar(share.unwrap_or(0.0), p.category(category), p).grow(1.0).min_w(0.0))
                .child(right(72.0, &bytes.map_or_else(|| "—".to_owned(), size), p.text, theme::BODY))
                .child(right(
                    44.0,
                    &share.map_or_else(|| "—".to_owned(), |s| format!("{:.0}%", s * 100.0)),
                    p.muted,
                    theme::BODY,
                )),
        );
    }
    card("overview/categories", p)
        .grow(4.0)
        // Room for the bars when the Inspector narrows the page; Locations gives way.
        .min_w(340.0)
        .child(section("Categories", p))
        .child(list)
}

/// The Owners with the largest Folder Size: name over kind, size. Nothing without Owner roots.
fn owners(o: &Overview, p: &Palette) -> Option<El> {
    if o.owners.is_empty() {
        return None;
    }
    let mut list = col().w_full();
    for (ix, r) in o.owners.iter().take(FILE_ROWS).enumerate() {
        list = list.child(
            list_row(format!("overview/owner/{ix}"), ix == 0, p)
                .label(r.name.as_str())
                .on_press(inspect(r.select.clone()))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(r.name.as_str()).font(theme::BODY).color(p.text).truncate())
                        .child(caption(r.kind, p)),
                )
                .child(text(size(r.size).as_str()).font(theme::BODY).color(p.text).nowrap()),
        );
    }
    Some(
        card("overview/owners", p)
            .w_full()
            .child(heading("Largest Owners", caption("Folder Size", p), p))
            .child(list),
    )
}

/// Up to `FILE_ROWS` files: Category swatch, name over folder and Location, then the size (and
/// when modified). A press shows the Entry in the Inspector.
fn file_rows(prefix: &str, rows: &[File], modified: bool, p: &Palette) -> El {
    let mut list = col().w_full();
    if rows.is_empty() {
        return list.child(caption("Nothing yet.", p).py(theme::GAP));
    }
    for (ix, r) in rows.iter().take(FILE_ROWS).enumerate() {
        let mut figures = col()
            .items_end()
            .child(text(size(r.size).as_str()).font(theme::BODY).color(p.text).nowrap());
        if modified {
            figures = figures.child(caption(&day(r.modified), p).nowrap());
        }
        list = list.child(
            list_row(format!("overview/{prefix}/{ix}"), ix == 0, p)
                .label(r.name.as_str())
                .on_press(inspect(r.select.clone()))
                .child(swatch(p.category(r.category)))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(r.name.as_str()).font(theme::BODY).color(p.text).truncate())
                        .child(caption(&format!("{} · {}", r.folder, r.place), p).truncate()),
                )
                .child(figures),
        );
    }
    list
}

fn largest(o: &Overview, p: &Palette) -> El {
    let all = widgets::button(
        "overview/largest/all",
        "View all",
        Button::Ghost,
        false,
        p,
        |s: &mut State, _: &mut Tx| explore("size:>1gb".to_owned())(s),
    );
    card("overview/largest", p)
        .grow(1.0)
        .min_w(0.0)
        .child(heading("Largest files", all, p))
        .child(file_rows("largest", &o.largest, false, p))
}

fn recent(s: &State, o: &Overview, p: &Palette) -> El {
    let described = if o.recent_default {
        "under ~, outside hidden folders".to_owned()
    } else {
        o.recent_query.clone()
    };
    let editing = s.overview.editing.is_some();
    let meta = row()
        .shrink()
        .min_w(0.0)
        .gap(theme::INNER)
        .center_y()
        .child(caption(&described, p).truncate().shrink().min_w(0.0))
        .child(widgets::button(
            "overview/recent/edit",
            "Edit Query",
            Button::Ghost,
            editing,
            p,
            |s: &mut State, _: &mut Tx| {
                let text = s.overview.data.recent_query.clone();
                s.overview.editing = Some(TextEdit::new(&text));
                s.overview.save_error = None;
            },
        ));
    let mut panel = card("overview/recent", p)
        .grow(1.0)
        .min_w(0.0)
        .child(heading("Recently modified", meta, p));
    if let Some(edit) = &s.overview.editing {
        let field = text_input(edit, theme::BODY)
            .key("overview/recent/query")
            .label("Recently modified Query")
            .single_line()
            .grow(1.0)
            .color(p.text)
            .on_edit(|s: &mut State| s.overview.editing.as_mut().expect("editing while the field is drawn"))
            .on_submit(|s: &mut State, _: &mut Tx| save(s, true));
        panel = panel
            .child(
                row()
                    .w_full()
                    .h(theme::CONTROL_H_SMALL)
                    .px(theme::GAP)
                    .center_y()
                    .radius(theme::RADIUS_CONTROL)
                    .fill(p.ground)
                    .border(1.0, p.border)
                    .child(field),
            )
            .child(
                row()
                    .gap(theme::INNER)
                    .child(widgets::button(
                        "overview/recent/save",
                        "Save",
                        Button::Secondary,
                        false,
                        p,
                        |s: &mut State, _: &mut Tx| save(s, true),
                    ))
                    .child(widgets::button(
                        "overview/recent/default",
                        "Use the default",
                        Button::Ghost,
                        false,
                        p,
                        |s: &mut State, _: &mut Tx| save(s, false),
                    ))
                    .child(widgets::button(
                        "overview/recent/cancel",
                        "Cancel",
                        Button::Ghost,
                        false,
                        p,
                        |s: &mut State, _: &mut Tx| {
                            s.overview.editing = None;
                            s.overview.save_error = None;
                        },
                    )),
            );
    }
    if let Some(e) = &s.overview.save_error {
        panel = panel.child(
            text(format!("The Query was not saved: {e}"))
                .font(theme::SMALL)
                .color(p.warning)
                .wrap(),
        );
    }
    if let Some(e) = &o.recent_error {
        panel = panel.child(
            text(format!("This Query cannot be used: {e}"))
                .font(theme::SMALL)
                .color(p.warning)
                .wrap(),
        );
    }
    panel.child(file_rows("recent", &o.recent, true, p))
}

/// Saves the edited Recently modified Query (`typed`), or the default.
fn save(s: &mut State, typed: bool) {
    let text = if typed {
        s.overview.editing.as_ref().map(|e| e.text.clone())
    } else {
        None
    };
    match model::save_recent_query(s, text) {
        Ok(()) => {
            s.overview.editing = None;
            s.overview.save_error = None;
        }
        Err(e) => s.overview.save_error = Some(e),
    }
}

/// "Today 21:58", "Yesterday 22:05", or the date.
fn day(nanos: i64) -> String {
    use chrono::{Local, TimeZone};
    let at: chrono::DateTime<Local> = Local.timestamp_nanos(nanos);
    match (Local::now().date_naive() - at.date_naive()).num_days() {
        0 => format!("Today {}", at.format("%H:%M")),
        1 => format!("Yesterday {}", at.format("%H:%M")),
        _ => at.format("%Y-%m-%d").to_string(),
    }
}

/// The headless scene's Overview: two Volumes, one of them a Remote with a 60-character name,
/// fixed answers and files.
pub fn scene(s: &mut State) {
    s.overview.data = Arc::new(model::scene(s.reading.now));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Reading;
    use rune::{Env, Runtime};

    fn runtime(dark: bool, size: (f32, f32)) -> Runtime<State> {
        let mut state = State {
            reading: Reading {
                now: 1_765_402_400,
                ..Reading::default()
            },
            ..State::default()
        };
        scene(&mut state);
        let mut rt = Runtime::new(
            state,
            crate::shell::view,
            size,
            Env {
                system_dark: dark,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        rt
    }

    #[test]
    fn a_long_remote_name_truncates_and_keeps_the_columns_where_they_are() {
        let long = runtime(false, theme::WINDOW);
        let name = long.presented("overview/lane/1/name").expect("the Remote's name").0;
        let who = long.presented("overview/lane/1/who").expect("its column").0;
        assert!(name[2] <= who[2] + 0.5, "the name {name:?} overflows its column {who:?}");
        // Both lanes keep the same bar and the same right-hand columns: the long name pushed nothing.
        let at = |key: &str| long.presented(key).unwrap().0;
        let (short, long_bar) = (at("overview/lane/0/bar"), at("overview/lane/1/bar"));
        assert_eq!((short[0], short[2]), (long_bar[0], long_bar[2]));
        assert_eq!(at("overview/lane/0/figures")[0], at("overview/lane/1/figures")[0]);
        assert_eq!(at("overview/lane/0/figures")[2], FIGURES_W);
    }

    #[test]
    fn a_lane_draws_its_categories_unindexed_space_and_free() {
        let rt = runtime(true, theme::WINDOW);
        for part in ["Video", "Document", "unindexed", "free"] {
            assert!(rt.presented(&format!("overview/lane/0/{part}")).is_some(), "{part}");
        }
        let legend = rt.a11y_json();
        assert!(legend.contains("Unindexed Space") && legend.contains("Free"));
    }

    #[test]
    fn pressing_a_category_opens_browse_with_its_query() {
        let mut s = State::default();
        explore("type:video".to_owned())(&mut s);
        assert_eq!((s.page, s.query.text.as_str()), (Page::Browse, "type:video"));
    }

    #[test]
    fn live_updates_held_at_login_show_a_card_whose_start_ends_the_hold() {
        assert!(runtime(false, theme::WINDOW).presented("overview/live-held").is_none());
        let mut rt = runtime(false, theme::WINDOW);
        rt.update(|s, _| s.live_held = true);
        rt.frame(0.1);
        assert!(rt.a11y_json().contains("Live updates have not started"));
        rt.click("overview/live-held/start");
        rt.frame(0.2);
        assert!(!rt.state.live_held);
        rt.frame(0.3);
        assert!(rt.presented("overview/live-held").is_none());
    }
}
