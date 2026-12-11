//! The look of the window: every colour, size and gap a page uses, light and dark.
//!
//! The `achromatic-ledger` style of ADR-0015, as ve-app draws it (`crates/ve-app/src/theme.rs`):
//! no colour on chrome, one near-black (white in dark) primary per screen, grey secondaries, 1px
//! edges, 8px card corners, five type sizes, one gap. Teal (`accent`) is the one data hue. Pages
//! take colours from [`Palette`] and sizes from the constants here, never literals of their own.

use rune::Color;
use rune::tok::TextStyle;
use ve_ui_model::settings::ThemeChoice;

/// Card corners.
pub const RADIUS_CARD: f32 = 8.0;
/// Buttons, the Query box, rail rows.
pub const RADIUS_CONTROL: f32 = 6.0;
/// Tags and chips.
pub const RADIUS_CHIP: f32 = 4.0;

/// The five type sizes. Nothing in the window uses another.
pub const TITLE: TextStyle = TextStyle::new(24.0, 600.0);
pub const SECTION: TextStyle = TextStyle::new(16.0, 600.0);
pub const KPI: TextStyle = TextStyle::new(30.0, 600.0);
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0);
pub const SMALL: TextStyle = TextStyle::new(12.0, 400.0);
/// `BODY` with weight, for a label that leads its row (rail rows, button labels).
pub const BODY_STRONG: TextStyle = TextStyle::new(14.0, 500.0);

/// The one gap between siblings.
pub const GAP: f32 = 12.0;
/// Inside one control or item: an icon or dot and its label, a chip's sides, a field's edge.
pub const INNER: f32 = 8.0;
/// Between the lines of one block (a rail card's lines, a number and its unit).
pub const TIGHT: f32 = 4.0;
/// The page gutter, and the title bar's and status strip's side padding.
pub const PAD: f32 = 24.0;
pub const CARD_PAD: f32 = 20.0;
pub const CONTROL_H: f32 = 36.0;
pub const CONTROL_H_SMALL: f32 = 28.0;
pub const NAV_ROW: f32 = 32.0;
/// A tag or chip, and the clear button inside a field.
pub const CHIP_H: f32 = 22.0;
/// A vertical divider between items on one line.
pub const DIVIDER_H: f32 = 14.0;
/// The dot before a line that reports something running.
pub const DOT: f32 = 6.0;
pub const ROW_H: f32 = 44.0;

/// The shell's fixed parts.
pub const TITLEBAR_H: f32 = 48.0;
pub const RAIL_W: f32 = 240.0;
pub const INSPECTOR_W: f32 = 300.0;
pub const DOCK_H: f32 = 40.0;
pub const STRIP_H: f32 = 32.0;
/// The Query box is wide enough to read whole, and no wider.
pub const QUERY_MAX_W: f32 = 720.0;
/// The window's size when it opens, and the smallest it may be.
pub const WINDOW: (f32, f32) = (1440.0, 900.0);
pub const WINDOW_MIN: (f32, f32) = (720.0, 480.0);

/// Every colour of one appearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    /// The window's background: rail, title bar, dock, strip.
    pub ground: Color,
    /// Cards, fields and the page area.
    pub surface: Color,
    /// Hover, secondary buttons, disabled fills.
    pub raised: Color,
    /// The chosen rail row, a pressed control.
    pub active: Color,
    /// Every 1px edge.
    pub border: Color,
    /// Dividers inside a card and the status strip's dividers.
    pub rule: Color,
    pub text: Color,
    pub muted: Color,
    /// The one data hue: used bars, progress, the Snapshot tick, a running Sync's dot.
    pub accent: Color,
    pub warning: Color,
    pub negative: Color,
    /// The one primary button of a screen, and its label.
    pub primary: Color,
    pub on_primary: Color,
    /// The eight Categories, in `Category::ALL` order: the Overview's bars, the Treemap, Browse.
    pub categories: [Color; 8],
    /// Free space on a Location's bar, and the track a bar fills.
    pub free: Color,
    /// Unindexed Space on a Location's bar.
    pub unindexed: Color,
}

fn hx(hex: &str) -> Color {
    rune::color::hex(hex).expect("a palette colour is valid hex")
}

impl Palette {
    pub fn light() -> Palette {
        Palette {
            dark: false,
            ground: hx("#f8f8f8"),
            surface: hx("#ffffff"),
            raised: hx("#eeeeee"),
            active: hx("#e9e9e9"),
            border: hx("#e6e6e6"),
            rule: hx("#e6e6e6"),
            text: hx("#0a0a0a"),
            muted: hx("#6b6b6b"),
            accent: hx("#1b6e66"),
            warning: hx("#92400e"),
            negative: hx("#c4242a"),
            primary: hx("#141414"),
            on_primary: hx("#ffffff"),
            categories: [
                hx("#35609a"),
                hx("#a8661a"),
                hx("#a0456f"),
                hx("#5f7d2a"),
                hx("#6256a0"),
                hx("#2c7f97"),
                hx("#9a5530"),
                hx("#6f6f6b"),
            ],
            free: hx("#e6e6e6"),
            unindexed: hx("#a9acab"),
        }
    }

    pub fn dark() -> Palette {
        Palette {
            dark: true,
            ground: hx("#111111"),
            surface: hx("#181818"),
            raised: hx("#222222"),
            active: hx("#262626"),
            border: hx("#2e2e2e"),
            rule: hx("#2e2e2e"),
            text: hx("#ffffff"),
            muted: hx("#b4b4b4"),
            accent: hx("#5fc4b8"),
            warning: hx("#e3a864"),
            negative: hx("#e5566f"),
            primary: hx("#ffffff"),
            on_primary: hx("#111111"),
            categories: [
                hx("#4a7fbf"),
                hx("#c98a3d"),
                hx("#c0638f"),
                hx("#86a44a"),
                hx("#8479c4"),
                hx("#3f9bb8"),
                hx("#bf7448"),
                hx("#8a8a85"),
            ],
            free: hx("#2e2e2e"),
            unindexed: hx("#666866"),
        }
    }

    /// The colour of `category`.
    pub fn category(&self, category: ve_core::Category) -> Color {
        self.categories[category as usize]
    }

    pub fn of(dark: bool) -> Palette {
        if dark { Palette::dark() } else { Palette::light() }
    }
}

/// Whether the window is dark: the Settings' choice, or the system's when it follows it.
pub fn is_dark(choice: ThemeChoice, system_dark: bool) -> bool {
    match choice {
        ThemeChoice::System => system_dark,
        ThemeChoice::Light => false,
        ThemeChoice::Dark => true,
    }
}

/// The window's native chrome (Rune's frame and caption buttons) for the Settings' choice, so
/// they match the colours the view draws.
pub fn scheme(choice: ThemeChoice) -> rune::ColorScheme {
    match choice {
        ThemeChoice::System => rune::ColorScheme::System,
        ThemeChoice::Light => rune::ColorScheme::Light,
        ThemeChoice::Dark => rune::ColorScheme::Dark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_choice_wins_over_the_system() {
        assert!(is_dark(ThemeChoice::System, true));
        assert!(!is_dark(ThemeChoice::System, false));
        assert!(!is_dark(ThemeChoice::Light, true));
        assert!(is_dark(ThemeChoice::Dark, false));
    }

    #[test]
    fn text_stands_out_from_its_ground_in_both_themes() {
        for p in [Palette::light(), Palette::dark()] {
            let gap = (p.text.luminance() - p.ground.luminance()).abs();
            assert!(gap > 0.5, "dark={} gap {gap}", p.dark);
            assert!((p.on_primary.luminance() - p.primary.luminance()).abs() > 0.5);
        }
    }
}
