//! The window's own controls: switch, segmented control, select and its menu, dialog, and the
//! labelled text field. Built only from `crate::theme`'s tokens and `Palette`, so every page that
//! uses them looks the same in light and dark (ADR-0015). Buttons are `widgets::button`.
//!
//! Each control is a plain function of what it shows; whether a select's menu or a dialog is open
//! is the page's state, and the page draws the menu or dialog at its root (an anchored overlay
//! inside a scroll area would be clipped by it).

use rune::{Align, Color, El, Side, TextEdit, Tx, col, el, row, text, text_input};

use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};

/// A switch's track.
const SWITCH_W: f32 = 36.0;
const SWITCH_H: f32 = 20.0;
const KNOB: f32 = 16.0;
/// A select's trigger, and the width its menu takes at least.
pub const SELECT_W: f32 = 150.0;
/// A dialog's width.
pub const DIALOG_W: f32 = 520.0;

/// A switch keyed `key`, labelled `label` for assistive technology. Pressing it runs `on_toggle`
/// with the state it asks for, unless it is disabled. On is the `primary` fill (black in light,
/// white in dark): no colour on chrome.
pub fn switch<S: 'static>(
    key: &str,
    label: &str,
    on: bool,
    disabled: bool,
    p: &Palette,
    on_toggle: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    let inset = (SWITCH_H - KNOB) / 2.0;
    let (track, knob) = match (on, disabled) {
        (_, true) => (p.raised, p.border),
        (true, false) => (p.primary, p.on_primary),
        (false, false) => (p.raised, p.surface),
    };
    let s = el()
        .key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(!disabled)
        .size(SWITCH_W, SWITCH_H)
        .radius(SWITCH_H / 2.0)
        .fill(track)
        .border(1.0, p.border)
        .child(
            el().size(KNOB, KNOB)
                .absolute(if on { SWITCH_W - KNOB - inset } else { inset }, inset)
                .radius(KNOB / 2.0)
                .fill(knob)
                .border(1.0, p.border)
                .a11y_hidden(),
        );
    if disabled {
        s.disabled(true)
    } else {
        s.on_press(move |s: &mut S, tx: &mut Tx| on_toggle(s, !on, tx))
    }
}

/// A switch and its line, the line muted when the switch is disabled.
pub fn switch_row<S: 'static>(
    key: &str,
    words: &str,
    on: bool,
    disabled: bool,
    p: &Palette,
    on_toggle: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    row()
        .key(format!("{key}/row"))
        .gap(theme::GAP)
        .center_y()
        .child(switch(key, words, on, disabled, p, on_toggle))
        .child(
            text(words)
                .font(theme::BODY)
                .color(if disabled { p.muted } else { p.text })
                .shrink()
                .wrap(),
        )
}

/// A segmented control keyed `key`: one segment per label, `chosen` filled. Pressing another
/// runs `on_pick` with its index.
pub fn segmented<S: 'static>(
    key: &str,
    labels: &[&str],
    chosen: usize,
    p: &Palette,
    on_pick: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
) -> El {
    let mut r = row()
        .key(key)
        .role("radiogroup")
        .h(theme::CONTROL_H_SMALL + theme::TIGHT)
        .padding(theme::TIGHT / 2.0)
        .gap(theme::TIGHT / 2.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.raised)
        .border(1.0, p.border);
    for (i, label) in labels.iter().enumerate() {
        let on = i == chosen;
        let pick = on_pick.clone();
        let mut seg = row()
            .key(format!("{key}/{label}"))
            .role("radio")
            .label(*label)
            .checked(on)
            .focusable(true)
            .h(theme::CONTROL_H_SMALL - theme::TIGHT)
            .px(theme::GAP)
            .center()
            .radius(theme::RADIUS_CHIP)
            .child(
                text(*label)
                    .font(theme::BODY_STRONG)
                    .color(if on { p.text } else { p.muted })
                    .a11y_hidden(),
            );
        seg = if on {
            seg.fill(p.surface).border(1.0, p.border)
        } else {
            seg.hover(p.active).on_press(move |s: &mut S, tx: &mut Tx| pick(s, i, tx))
        };
        r = r.child(seg);
    }
    r
}

/// A select's trigger keyed `key`, showing `shown`: pressing it runs `on_open`. Its menu is
/// [`select_menu`], which the page draws at its root while the select is open.
pub fn select<S: 'static>(key: &str, label: &str, shown: &str, open: bool, p: &Palette, on_open: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    row()
        .key(key)
        .role("combobox")
        .label(label)
        .focusable(true)
        .w(SELECT_W)
        .h(theme::CONTROL_H_SMALL)
        .px(theme::INNER)
        .gap(theme::INNER)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if open { p.active } else { p.surface })
        .border(1.0, p.border)
        .hover(p.active)
        .on_press(on_open)
        .child(text(shown).font(theme::BODY).color(p.text).grow(1.0).truncate())
        .child(text("▾").font(theme::SMALL).color(p.muted).a11y_hidden())
}

/// The read-only stand-in for a select, as an Offline Volume's sync interval.
pub fn fixed_select(key: &str, shown: &str, p: &Palette) -> El {
    row()
        .key(key)
        .w(SELECT_W)
        .h(theme::CONTROL_H_SMALL)
        .px(theme::INNER)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .border(1.0, p.border)
        .child(text(shown).font(theme::BODY).color(p.muted).truncate())
}

/// The open menu of the select keyed `anchor`: one row per choice, `chosen` marked. Picking runs
/// `on_pick`; Esc, or a press outside, runs `on_close`.
pub fn select_menu<S: 'static>(
    anchor: &str,
    choices: &[String],
    chosen: usize,
    p: &Palette,
    on_pick: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
    on_close: impl Fn(&mut S) + 'static,
) -> El {
    let mut menu = col()
        .key(format!("{anchor}/menu"))
        .role("listbox")
        .min_w(SELECT_W)
        .padding(theme::TIGHT)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.surface)
        .border(1.0, p.border)
        .anchored_fit(anchor, Side::Bottom, Align::Start, theme::TIGHT)
        .modal(true, on_close);
    for (i, choice) in choices.iter().enumerate() {
        let pick = on_pick.clone();
        let on = i == chosen;
        menu = menu.child(
            row()
                .key(format!("{anchor}/menu/{i}"))
                .role("option")
                .label(choice.as_str())
                .checked(on)
                .focusable(true)
                .h(theme::CONTROL_H_SMALL)
                .px(theme::INNER)
                .gap(theme::INNER)
                .center_y()
                .radius(theme::RADIUS_CHIP)
                .fill(if on { p.active } else { Color::TRANSPARENT })
                .hover(p.active)
                .on_press(move |s: &mut S, tx: &mut Tx| pick(s, i, tx))
                .child(text(choice.as_str()).font(theme::BODY).color(p.text).grow(1.0))
                .child(text(if on { "✓" } else { " " }).font(theme::SMALL).color(p.muted).a11y_hidden()),
        );
    }
    menu
}

/// A single-line text field bound to the `TextEdit` `edit` returns. `secret` masks what is typed.
pub fn field<S: 'static>(
    key: &str,
    label: &str,
    value: &TextEdit,
    placeholder: &str,
    secret: bool,
    p: &Palette,
    edit: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
) -> El {
    let mut input = text_input(value, theme::BODY)
        .key(key)
        .label(label)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(p.text)
        .placeholder(placeholder, p.muted)
        .on_edit(edit);
    if secret {
        input = input.secure();
    }
    input
}

/// The box a [`field`] sits in.
pub fn field_box(field: El, p: &Palette) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .h(theme::CONTROL_H)
        .px(theme::INNER)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(field)
}

/// A field with its label above it.
pub fn labelled(label: &str, field: El, p: &Palette) -> El {
    col()
        .grow(1.0)
        .min_w(0.0)
        .gap(theme::INNER)
        .child(text(label).font(theme::BODY_STRONG).color(p.text))
        .child(field_box(field, p))
}

/// A dialog keyed `key` titled `title` over a scrim on the whole window (`window`, from
/// `Cx::window_size`): `body`, then `footer` (its buttons, right-aligned: [`dialog_button`]s, or
/// a [`confirm_footer`]). It is modal: it takes focus, the window behind is inert (the window's
/// own keys too: `keys::capture` passes every key on while one is open), Esc runs `on_close`, as
/// does a press outside it. Tab moves between its buttons, Space presses the focused one, and
/// Return presses the default one.
pub fn dialog<S: 'static>(
    key: &str,
    title: &str,
    body: El,
    footer: El,
    window: (f32, f32),
    p: &Palette,
    on_close: impl Fn(&mut S) + 'static,
) -> El {
    // A scrim of the ground colour, mostly opaque: the theme has no shadow or black to dim with.
    let scrim = p.ground.alpha(0.72);
    el().key(format!("{key}/scrim"))
        .anchored_backdrop("shell")
        .size(window.0, window.1)
        .center()
        .fill(scrim)
        .child(
            col()
                .key(key)
                .role("dialog")
                .label(title)
                .modal(true, on_close)
                .w(DIALOG_W)
                .padding(theme::PAD)
                .gap(theme::GAP)
                .radius(theme::RADIUS_CARD)
                .fill(p.surface)
                .border(1.0, p.border)
                .child(text(title).font(theme::SECTION).color(p.text))
                .child(body)
                .child(footer),
        )
}

/// A dialog's button: [`widgets::button`] that Tab reaches and Space presses. `default`: Return
/// presses it wherever focus is in the dialog (Rune's `default_button`).
pub fn dialog_button<S: 'static>(
    key: &str,
    label: &str,
    kind: Kind,
    disabled: bool,
    default: bool,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let b = widgets::button(key, label, kind, disabled, p, on_press);
    match (disabled, default) {
        (true, _) => b,
        (false, true) => b.focusable(true).default_button(),
        (false, false) => b.focusable(true),
    }
}

/// A confirmation's footer: Cancel (keyed `KEY/cancel`, running `on_cancel`) and the default
/// button `ok` (keyed `KEY/ok`, running `on_ok`; Return presses it). Every confirmation uses it, so
/// they all take the same keys.
pub fn confirm_footer<S: 'static>(
    key: &str,
    ok: &str,
    ok_disabled: bool,
    p: &Palette,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_ok: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    row()
        .w_full()
        .gap(theme::INNER)
        .justify_end()
        .child(dialog_button(
            &format!("{key}/cancel"),
            "Cancel",
            Kind::Secondary,
            false,
            false,
            p,
            on_cancel,
        ))
        .child(dialog_button(&format!("{key}/ok"), ok, Kind::Primary, ok_disabled, true, p, on_ok))
}
