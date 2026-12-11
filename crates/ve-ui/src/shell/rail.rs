//! The rail of Modules on the left (ADR-0015): labels, not icons; Overview, the groups of
//! `pages::PAGES` in order, then the foot pages (the Work block and Settings) below the gap.

use rune::{El, col, el, row, text};
use ve_engine::ui::{Command, Page};

use crate::commands;
use crate::pages::{self, PageDef, RailGroup};
use crate::state::State;
use crate::theme::{self, Palette};

pub fn view(s: &State, p: &Palette) -> El {
    let mut rail = col()
        .key("rail")
        .w(theme::RAIL_W)
        .h_full()
        .pt(theme::GAP)
        .px(theme::GAP)
        .pb(theme::GAP)
        .fill(p.ground)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.border)
        .child(
            row()
                .h(theme::NAV_ROW)
                .px(theme::INNER)
                .center_y()
                .child(text(ve_ui_model::APP_NAME).font(theme::BODY_STRONG).color(p.text)),
        );
    let mut group: Option<RailGroup> = None;
    for def in pages::PAGES.iter().filter(|d| !d.foot && (d.shown)(s)) {
        if let Some(g) = def.group
            && def.group != group
        {
            rail = rail.child(
                row()
                    .key(format!("rail/group/{}", g.label()))
                    .h(theme::NAV_ROW)
                    .px(theme::INNER)
                    .pt(theme::GAP)
                    .center_y()
                    .child(text(g.label()).font(theme::SMALL).color(p.muted)),
            );
        }
        group = def.group;
        rail = rail.child(nav(def, s, p));
    }
    rail = rail.child(el().grow(1.0));
    for def in pages::PAGES.iter().filter(|d| d.foot && (d.shown)(s)) {
        rail = rail.child(if def.page == Page::Work { work_block(s, p) } else { nav(def, s, p) });
    }
    rail
}

/// The chord that opens `page`, as a hint at the end of its rail row.
fn chord_hint(page: Page, p: &Palette) -> Option<El> {
    page.key()
        .map(|k| text(crate::keys::chord(k).as_str()).font(theme::SMALL).color(p.muted))
}

/// A rail row; the shown page's row is filled.
fn nav(def: &'static PageDef, s: &State, p: &Palette) -> El {
    let chosen = s.page == def.page;
    let indent = if def.group.is_some() {
        theme::INNER + theme::GAP
    } else {
        theme::INNER
    };
    let page = def.page;
    let mut r = row()
        .key(format!("rail/{}", page.name()))
        .role("tab")
        .label(def.rail_label())
        .h(theme::NAV_ROW)
        .pl(indent)
        .pr(theme::INNER)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .hover(p.active)
        .on_press(move |s: &mut State| {
            let _ = commands::run(s, Command::Open(page));
        })
        .child(
            text(def.rail_label())
                .font(theme::BODY)
                .color(if chosen { p.text } else { p.muted })
                .grow(1.0),
        );
    r = r.children(chord_hint(page, p));
    if chosen { r.fill(p.active) } else { r }
}

/// The Work block: Tasks (Paused ones counted apart), Locations, and the Proposals waiting, as
/// one button that opens Work.
fn work_block(s: &State, p: &Palette) -> El {
    let snap = &s.reading;
    let work = &s.work.snap;
    // The Work page's reading counts Paused Tasks; the Engine's reading may be newer.
    let paused = work.paused().min(snap.tasks_running);
    let tasks = crate::pages::work::rail_tasks(snap.tasks_running, paused);
    let locations = match (snap.locations, snap.offline) {
        (1, 0) => "1 Location".to_owned(),
        (n, 0) => format!("{n} Locations"),
        (n, off) => format!("{n} Locations, {off} Offline"),
    };
    let waiting = work.pending().count();
    let chosen = s.page == Page::Work;
    let mut block = col()
        .key("rail/work")
        .role("tab")
        .label("Work")
        .w_full()
        .padding(theme::INNER)
        .gap(theme::TIGHT)
        .radius(theme::RADIUS_CARD)
        .fill(if chosen { p.active } else { p.surface })
        .border(1.0, p.border)
        .hover(p.active)
        .on_press(|s: &mut State| {
            let _ = commands::run(s, Command::Open(Page::Work));
        })
        .child(
            row()
                .w_full()
                .child(text("Work").font(theme::BODY_STRONG).color(p.text).grow(1.0))
                .children(chord_hint(Page::Work, p)),
        )
        .child(
            text(tasks.as_str())
                .key("rail/work/tasks")
                .font(theme::SMALL)
                .color(if paused > 0 { p.warning } else { p.muted }),
        );
    // The first running Task, as rc.1: its progress and label.
    if let Some(t) = work.running.first() {
        if let Some(f) = t.fraction() {
            block = block.child(
                row()
                    .key("rail/work/progress")
                    .w_full()
                    .h(theme::TIGHT)
                    .radius(theme::TIGHT / 2.0)
                    .fill(p.rule)
                    .clip_x()
                    .child(el().h_full().w_frac(f).fill(if t.paused { p.muted } else { p.accent })),
            );
        }
        block = block.child(text(t.label.as_str()).key("rail/work/first").font(theme::SMALL).color(p.muted));
    }
    block = block.child(text(locations.as_str()).font(theme::SMALL).color(p.muted));
    if waiting > 0 {
        let words = if waiting == 1 {
            "1 Proposal waiting".to_owned()
        } else {
            format!("{waiting} Proposals waiting")
        };
        block = block.child(text(words).key("rail/work/proposals").font(theme::SMALL).color(p.warning));
    }
    block
}
