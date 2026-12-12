//! The small parts every page draws the same way: buttons, captions, tags, dividers. A page
//! that needs one of these uses it from here, so the look stays one.

use crate::theme::{self, Palette};
use rune::{Color, El, Tx, el, row, text};

/// What a button is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The one action a screen leads with (near-black in light, white in dark).
    Primary,
    /// Any other action.
    Secondary,
    /// An action that should not draw the eye: no fill until hovered.
    Ghost,
}

/// A button's fill and label colour. Disabled, every kind takes the same muted fill and grey
/// label, so a disabled primary never stays the brightest control on the page (#114).
pub fn button_colors(kind: Kind, disabled: bool, p: &Palette) -> (Color, Color) {
    match (kind, disabled) {
        (Kind::Ghost, true) => (Color::TRANSPARENT, p.muted),
        (_, true) => (p.raised, p.muted),
        (Kind::Primary, false) => (p.primary, p.on_primary),
        (Kind::Secondary, false) => (p.raised, p.text),
        (Kind::Ghost, false) => (Color::TRANSPARENT, p.text),
    }
}

/// A button keyed `key`. Pressing it runs `on_press` unless it is disabled.
pub fn button<S: 'static>(
    key: &str,
    label: &str,
    kind: Kind,
    disabled: bool,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let (fill, ink) = button_colors(kind, disabled, p);
    let b = row()
        .key(key)
        .role("button")
        .label(label)
        .h(theme::CONTROL_H_SMALL)
        .px(theme::GAP)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .child(text(label).font(theme::BODY_STRONG).color(ink));
    if disabled {
        b.disabled(true)
    } else {
        let hover = match kind {
            Kind::Primary => p.primary,
            _ => p.active,
        };
        b.hover(hover).on_press(on_press)
    }
}

/// Muted small text.
pub fn caption(words: &str, p: &Palette) -> El {
    text(words).font(theme::SMALL).color(p.muted)
}

/// A page's title row.
pub fn page_title(words: &str, p: &Palette) -> El {
    text(words).key("page/title").font(theme::TITLE).color(p.text)
}

/// A small neutral tag, such as the Query's scope chip.
pub fn tag(key: &str, words: &str, p: &Palette) -> El {
    row()
        .key(key)
        .h(theme::CHIP_H)
        .px(theme::INNER)
        .center_y()
        .radius(theme::RADIUS_CHIP)
        .fill(p.raised)
        .child(text(words).font(theme::SMALL).color(p.muted))
}

/// A 1px vertical divider, as between the status strip's items.
pub fn divider(key: String, p: &Palette) -> El {
    el().key(key).w(1.0).h(theme::DIVIDER_H).fill(p.rule)
}

/// A dot in `color`, before a line that reports something running.
pub fn dot(color: Color) -> El {
    el().size(theme::DOT, theme::DOT).radius(theme::DOT / 2.0).fill(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disabled_primary_has_the_muted_fill_not_the_primary_one() {
        for p in [Palette::light(), Palette::dark()] {
            let (fill, ink) = button_colors(Kind::Primary, true, &p);
            assert_ne!(fill, p.primary, "dark={}", p.dark);
            assert_eq!((fill, ink), button_colors(Kind::Secondary, true, &p), "dark={}", p.dark);
            assert_eq!(ink, p.muted);
            assert_eq!(button_colors(Kind::Primary, false, &p).0, p.primary);
        }
    }
}
