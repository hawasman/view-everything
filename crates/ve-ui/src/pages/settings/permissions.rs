//! The Permissions section: agents' requests waiting for approval, then every Permission granted,
//! when, and a switch that revokes it. Every kind the Engine holds is listed (the Live updates
//! and Traffic helpers, the Requested names monitor, start at login, an agent's reading and
//! Proposals per Module, and any kind added later), each with what revoking it undoes.

use rune::{El, Tx, col, el, row, text};
use ve_engine::permissions::{Kind, Permission};

use super::{Asking, permission_changed, section, set_permission};
use crate::controls;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind as ButtonKind};

pub fn view(s: &State, p: &Palette) -> El {
    let reading = &s.reading.settings;
    let now = s.reading.now;
    let mut card = col().w_full().gap(theme::GAP);
    if reading.permissions.is_empty() && reading.asking.is_empty() {
        card = card.child(widgets::caption("No Permissions granted", p).key("settings/permissions/none"));
    }
    for (ix, asking) in reading.asking.iter().enumerate() {
        card = card.child(request(ix, asking, &reading.permissions, now, p));
    }
    if !reading.asking.is_empty() && !reading.permissions.is_empty() {
        card = card.child(el().w_full().h(1.0).fill(p.rule));
    }
    for (ix, permission) in reading.permissions.iter().enumerate() {
        card = card.child(granted(ix, permission, s.settings.login_busy, p));
    }
    section(
        "permissions",
        "Permissions",
        "Every approval you granted, and when. Switching one off revokes it fully: a helper stops and is not started again, the login entry is removed, an agent is refused from its next request. Agents asking for access wait here for 10 minutes.",
        card,
        p,
    )
}

/// An agent's request: who asks for what, its code and how long it has left, and Approve.
fn request(ix: usize, asking: &Asking, granted: &[Permission], now: i64, p: &Palette) -> El {
    let minutes = (asking.expires_at - now).max(0).unsigned_abs().div_ceil(60);
    // Another key under a name already approved: approving moves the Permission to it.
    let replaces = granted
        .iter()
        .any(|g| g.kind == asking.kind && g.subject == asking.agent && g.module.as_deref() == Some(asking.module.as_str()));
    let how = if replaces {
        format!(
            "Already approved under this name with another key; approving replaces it. Approve here or run ve mcp --approve {}",
            asking.code
        )
    } else {
        format!("Approve here or run ve mcp --approve {}", asking.code)
    };
    let code = asking.code.clone();
    row()
        .key(format!("settings/permissions/asking/{ix}"))
        .w_full()
        .gap(theme::GAP)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(theme::TIGHT)
                .child(
                    text(format!("{} asks to {}", asking.agent, asking.what))
                        .font(theme::BODY_STRONG)
                        .color(p.text)
                        .w_full()
                        .wrap(),
                )
                .child(caption(
                    &format!("{} · Code {} · Expires in {minutes} min", asking.kind.label(), asking.code),
                    p,
                ))
                .child(caption(&how, p)),
        )
        .child(widgets::button(
            &format!("settings/permissions/asking/{ix}/approve"),
            "Approve",
            ButtonKind::Secondary,
            false,
            p,
            move |s: &mut State, tx: &mut Tx| {
                let Some(engine) = s.engine.clone() else { return };
                let approved = engine.agents().approve(&code, chrono::Utc::now().timestamp());
                permission_changed(s, approved.map(drop), tx);
            },
        ))
}

/// A granted Permission: its switch (off revokes it), what it is on and since when, and what
/// revoking undoes.
fn granted(ix: usize, permission: &Permission, login_busy: bool, p: &Palette) -> El {
    let Permission {
        kind,
        subject,
        granted_at,
        module,
        ..
    } = permission.clone();
    let on = match &module {
        Some(module) => format!("{subject} · {module}"),
        None => subject.clone(),
    };
    let about = match granted_at {
        Some(at) => format!("{on} · Granted {}", ve_ui_model::format::time(at.saturating_mul(1_000_000_000))),
        None => format!("{on} · Granted before this version"),
    };
    row()
        .key(format!("settings/permissions/granted/{ix}"))
        .w_full()
        .gap(theme::GAP)
        .child(controls::switch(
            &format!("settings/permissions/granted/{ix}/revoke"),
            &format!("Revoke {}", kind.label()),
            true,
            kind == Kind::StartAtLogin && login_busy,
            p,
            move |s: &mut State, on: bool, tx: &mut Tx| {
                if on {
                    return;
                }
                match &module {
                    Some(module) => {
                        let Some(engine) = s.engine.clone() else { return };
                        let revoked = engine.agents().revoke(&subject, kind, module);
                        permission_changed(s, revoked, tx);
                    }
                    None if subject == kind.subject() => set_permission(s, kind, false, tx),
                    None => {
                        let Some(engine) = s.engine.clone() else { return };
                        let revoked = engine.permissions().revoke(kind, &subject);
                        permission_changed(s, revoked, tx);
                    }
                }
            },
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(theme::TIGHT)
                .child(text(kind.label()).font(theme::BODY_STRONG).color(p.text))
                .child(caption(&about, p))
                .child(caption(kind.revoke_note(), p)),
        )
}

fn caption(words: &str, p: &Palette) -> El {
    text(words).font(theme::SMALL).color(p.muted).w_full().wrap()
}
