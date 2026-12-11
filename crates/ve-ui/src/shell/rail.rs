//! The rail of Modules on the left (ADR-0015): labels, not icons; Overview, the groups of
//! `pages::PAGES` in order, then the Work block and Settings at the foot.

use rune::{El, col, el, row, text};
use ve_engine::ui::{Command, Page};

use crate::commands;
use crate::pages::{self, PageDef};
use crate::state::State;
use crate::theme::{self, Palette};

/// Pages the rail puts at its foot, below the gap: the Work block and Settings.
const FOOT: [Page; 2] = [Page::Work, Page::Settings];

pub fn view(s: &State, p: &Palette) -> El {
    let mut rail = col()
        .key("rail")
        .w(theme::RAIL_W)
        .h_full()
        .pt(20.0)
        .px(theme::GAP)
        .pb(theme::GAP)
        .gap(2.0)
        .fill(p.ground)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.border)
        .child(
            row()
                .h(theme::NAV_ROW)
                .px(8.0)
                .center_y()
                .child(text(ve_ui_model::APP_NAME).font(theme::BODY_STRONG).color(p.text)),
        );
    let mut group: Option<&str> = None;
    for def in pages::PAGES.iter().filter(|d| !FOOT.contains(&d.page) && (d.shown)(s)) {
        if def.group.is_some() && def.group != group {
            rail = rail.child(
                row()
                    .key(format!("rail/group/{}", def.group.unwrap_or_default()))
                    .h(28.0)
                    .px(8.0)
                    .pt(12.0)
                    .center_y()
                    .child(text(def.group.unwrap_or_default()).font(theme::SMALL).color(p.muted)),
            );
        }
        group = def.group;
        rail = rail.child(nav(def, s, p));
    }
    rail = rail.child(el().grow(1.0)).child(work_block(s, p));
    rail.child(nav(pages::def(Page::Settings), s, p))
}

/// A rail row; the shown page's row is filled.
fn nav(def: &'static PageDef, s: &State, p: &Palette) -> El {
    let chosen = s.page == def.page;
    let indent = if def.group.is_some() { 20.0 } else { 8.0 };
    let page = def.page;
    let mut r = row()
        .key(format!("rail/{}", page.name()))
        .role("tab")
        .label(def.rail_label())
        .h(theme::NAV_ROW)
        .pl(indent)
        .pr(8.0)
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
    if let Some(key) = page.key() {
        r = r.child(text(crate::keys::chord(key).as_str()).font(theme::SMALL).color(p.muted));
    }
    if chosen { r.fill(p.active) } else { r }
}

/// The Work block: Tasks and Locations as one button that opens Work.
fn work_block(s: &State, p: &Palette) -> El {
    let snap = &s.snapshot;
    let tasks = match snap.tasks_running {
        0 => "No Tasks running".to_owned(),
        1 => "1 Task running".to_owned(),
        n => format!("{n} Tasks running"),
    };
    let locations = match (snap.locations, snap.offline) {
        (1, 0) => "1 Location".to_owned(),
        (n, 0) => format!("{n} Locations"),
        (n, off) => format!("{n} Locations, {off} Offline"),
    };
    let chosen = s.page == Page::Work;
    col()
        .key("rail/work")
        .role("tab")
        .label("Work")
        .w_full()
        .padding(10.0)
        .gap(4.0)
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
                .child(text(crate::keys::chord("3").as_str()).font(theme::SMALL).color(p.muted)),
        )
        .child(text(tasks.as_str()).font(theme::SMALL).color(p.muted))
        .child(text(locations.as_str()).font(theme::SMALL).color(p.muted))
}
