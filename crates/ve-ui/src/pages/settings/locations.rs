//! The Locations section: each mounted Volume with its sync interval, Index switch and Sync now;
//! each Remote with Sync now, Edit and Remove; each Offline Location with Forget; the default
//! sync interval; and Add Remote.

use rune::{El, Tx, col, el, row, text};
use ve_core::Remote;
use ve_engine::last_synced_label;
use ve_scan::VolumeInfo;

use super::{Menu, commit, remote, section, select};
use crate::controls::{self, SELECT_W};
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};

/// The Index column: a switch's width.
const INDEX_W: f32 = 36.0;
/// The last column: Sync now, Forget or Remove.
const ACTION_W: f32 = 96.0;

pub fn view(s: &State, p: &Palette) -> El {
    let page = &s.settings;
    let reading = &s.reading.settings;
    let mounted = reading.mounted.as_deref().unwrap_or_default();
    let mut rows: Vec<El> = Vec::new();
    for volume in mounted {
        rows.push(volume_row(s, volume, p));
    }
    for remote in &page.settings.remotes {
        rows.push(remote_row(s, remote, p));
    }
    for (identity, mount) in &reading.offline {
        rows.push(offline_row(identity, mount, p));
    }
    let mut card = col()
        .w_full()
        .child(row().w_full().pb(theme::GAP).child(el().grow(1.0)).child(widgets::button(
            "settings/add-remote",
            "Add Remote",
            Kind::Secondary,
            false,
            p,
            |s: &mut State, _: &mut Tx| remote::open(s, None),
        )))
        .child(
            line()
                .key("settings/locations/head")
                .pb(theme::INNER)
                .child(text("Location").font(theme::SMALL).color(p.muted).grow(1.0))
                .child(text("Sync interval").font(theme::SMALL).color(p.muted).w(SELECT_W))
                .child(text("Index").font(theme::SMALL).color(p.muted).w(INDEX_W))
                .child(el().w(ACTION_W)),
        );
    for r in rows {
        card = card.child(r.border_sides([1.0, 0.0, 0.0, 0.0], p.rule));
    }
    card = card.child(
        line()
            .key("settings/locations/default")
            .pt(theme::GAP)
            .border_sides([1.0, 0.0, 0.0, 0.0], p.rule)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(theme::TIGHT)
                    .child(text("Default sync interval").font(theme::BODY_STRONG).color(p.text))
                    .child(
                        text("For Volumes without their own interval, synced while running")
                            .font(theme::SMALL)
                            .color(p.muted)
                            .w_full()
                            .wrap(),
                    ),
            )
            .child(select(
                Menu::Default,
                "Default sync interval",
                page.settings.refresh_minutes,
                page,
                p,
            ))
            .child(el().w(INDEX_W))
            .child(el().w(ACTION_W)),
    );
    section(
        "locations",
        "Locations",
        "Volumes are indexed by default. Removable Volumes and mounted network shares are opt-in. An Offline Location stays searchable until you forget it. Remotes are read-only and sync only when you ask unless you set an interval.",
        card,
        p,
    )
}

/// One row of the Locations table: its columns line up with the header's.
fn line() -> El {
    row().w_full().gap(theme::GAP).center_y()
}

/// A row's name and the line under it.
fn about(name: &str, tag: Option<El>, note: El, p: &Palette) -> El {
    col()
        .grow(1.0)
        .min_w(0.0)
        .gap(theme::TIGHT)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(theme::INNER)
                .center_y()
                .child(text(name).font(theme::BODY_STRONG).color(p.text).truncate())
                .children(tag),
        )
        .child(note)
}

fn note(words: &str, p: &Palette) -> El {
    text(words).font(theme::SMALL).color(p.muted).truncate()
}

/// Sync now, or "Syncing…" while it does.
fn sync_now(key: &str, identity: &str, syncing: bool, p: &Palette) -> El {
    if syncing {
        return row()
            .key(key)
            .gap(theme::INNER)
            .center_y()
            .child(widgets::dot(p.accent))
            .child(text("Syncing…").font(theme::SMALL).color(p.muted));
    }
    let identity = identity.to_owned();
    widgets::button(key, "Sync now", Kind::Ghost, false, p, move |s: &mut State, _: &mut Tx| {
        if let Some(engine) = &s.engine {
            engine.sync_location(identity.clone());
        }
    })
}

fn volume_row(s: &State, volume: &VolumeInfo, p: &Palette) -> El {
    let page = &s.settings;
    let id = &volume.identity;
    let name = ve_ui_model::locations::volume_name(volume);
    // A Local Volume is the default and needs no tag; the others say what they are.
    let kind = if volume.network {
        Some("Network share")
    } else if volume.removable {
        Some("Removable")
    } else {
        None
    };
    let mut notes = vec![volume.mount.display().to_string(), volume.fs_type.clone()];
    if volume.read_only {
        notes.push("read-only".into());
    }
    let indexed = page.settings.is_indexed(volume);
    let toggled = volume.clone();
    line()
        .key(format!("settings/volume/{id}"))
        .py(theme::INNER)
        .child(about(
            &name,
            kind.map(|k| widgets::tag(&format!("settings/volume/{id}/kind"), k, p)),
            note(&notes.join(" · "), p),
            p,
        ))
        .child(select(
            Menu::Volume(id.clone()),
            &format!("Sync interval of {name}"),
            page.settings.refresh_minutes_for(volume),
            page,
            p,
        ))
        .child(controls::switch(
            &format!("settings/volume/{id}/index"),
            &format!("Index {name}"),
            indexed,
            false,
            p,
            move |s: &mut State, on, tx: &mut Tx| {
                s.settings.settings.set_indexed(&toggled, on);
                commit(s, tx);
            },
        ))
        .child(row().w(ACTION_W).child(sync_now(
            &format!("settings/volume/{id}/sync"),
            id,
            s.reading.settings.syncing.contains(id),
            p,
        )))
}

fn remote_row(s: &State, remote: &Remote, p: &Palette) -> El {
    let page = &s.settings;
    let id = remote.identity();
    let synced = s.reading.settings.remote_synced.get(&id).copied().flatten();
    let last = last_synced_label(Some(synced), s.reading.now).unwrap_or_default();
    let name = page.settings.remote_display_name(remote);
    let mut under = row().w_full().min_w(0.0).gap(theme::INNER).center_y();
    if page.settings.remote_name(remote).is_some() {
        under = under.child(note(&remote.label(), p).shrink());
    }
    let edited = remote.clone();
    let removed = remote.clone();
    under = under
        .child(text(format!("{last} · Read-only")).font(theme::SMALL).color(p.muted))
        .child(sync_now(
            &format!("settings/remote/{id}/sync"),
            &id,
            s.reading.settings.syncing.contains(&id),
            p,
        ))
        .child(widgets::button(
            &format!("settings/remote/{id}/edit"),
            "Edit",
            Kind::Ghost,
            false,
            p,
            move |s: &mut State, _: &mut Tx| remote::open(s, Some(edited.clone())),
        ));
    line()
        .key(format!("settings/remote/{id}"))
        .py(theme::INNER)
        .child(about(
            &name,
            Some(widgets::tag(
                &format!("settings/remote/{id}/kind"),
                &format!("Remote · {}", remote.kind()),
                p,
            )),
            under,
            p,
        ))
        .child(select(
            Menu::Remote(id.clone()),
            &format!("Sync interval of {name}"),
            page.settings.remote_refresh_minutes(remote),
            page,
            p,
        ))
        .child(el().w(INDEX_W))
        .child(row().w(ACTION_W).child(widgets::button(
            &format!("settings/remote/{id}/remove"),
            "Remove",
            Kind::Ghost,
            false,
            p,
            move |s: &mut State, tx: &mut Tx| {
                ve_scan::remote::forget_secret(&removed);
                s.settings.settings.remove_remote(&removed);
                commit(s, tx);
            },
        )))
}

fn offline_row(identity: &str, mount: &std::path::Path, p: &Palette) -> El {
    let (id, path) = (identity.to_owned(), mount.to_owned());
    line()
        .key(format!("settings/offline/{identity}"))
        .py(theme::INNER)
        .child(about(
            &mount.display().to_string(),
            Some(
                row()
                    .key(format!("settings/offline/{identity}/tag"))
                    .h(theme::CHIP_H)
                    .px(theme::INNER)
                    .center_y()
                    .radius(theme::RADIUS_CHIP)
                    .fill(p.raised)
                    .child(text("Offline").font(theme::SMALL).color(p.warning)),
            ),
            note("Searchable, not changeable", p),
            p,
        ))
        .child(controls::fixed_select(
            &format!("settings/offline/{identity}/every"),
            "On plug-in",
            p,
        ))
        .child(el().w(INDEX_W))
        .child(row().w(ACTION_W).child(widgets::button(
            &format!("settings/offline/{identity}/forget"),
            "Forget",
            Kind::Ghost,
            false,
            p,
            move |s: &mut State, tx: &mut Tx| {
                s.settings.settings.forget(&id, &path);
                commit(s, tx);
                if let Some(engine) = &s.engine {
                    engine.forget(id.clone());
                }
            },
        )))
}
