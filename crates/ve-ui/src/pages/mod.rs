//! The pages, one module each, and the registry the shell reads them from.
//!
//! A page is a module here exporting `pub const PAGE: PageDef`, and one line in [`PAGES`]. The
//! shell draws the rail, title bar, Inspector, Timeline dock and status strip around it; a page
//! draws only its own area (title row first), with colours and sizes from `crate::theme`.

use rune::{Cx, El};
use ve_engine::ui::Page;

use crate::state::State;
use crate::theme::Palette;

pub mod apps;
pub mod browse;
pub mod cleaner;
pub mod duplicates;
pub mod network;
pub mod overview;
pub mod performance;
pub mod settings;
pub mod work;

/// A page as the shell knows it.
pub struct PageDef {
    pub page: Page,
    /// Its title row, and its row in the rail unless `rail` says otherwise.
    pub title: &'static str,
    /// Its rail row's label, where it differs from the title.
    pub rail: Option<&'static str>,
    /// The rail group it sits under, or none.
    pub group: Option<RailGroup>,
    /// Whether the Query filters it. Typing a Query on a page without one opens Browse.
    pub has_query: bool,
    /// Whether the rail puts it at its foot, below the gap (the Work block and Settings).
    pub foot: bool,
    /// Whether the rail shows it now: a Module without data is not drawn (ADR-0015).
    pub shown: fn(&State) -> bool,
    /// Draws the page's area.
    pub view: fn(&State, &mut Cx<State>, &Palette) -> El,
    /// The page's lane on the Timeline dock, drawn under the dock's row while the page shows:
    /// its Module over time. The lane takes its own pointer and keys (a press or drag scrubs the
    /// Moment through `commands::run`).
    pub lane: Option<fn(&State, &Palette) -> El>,
    /// What the Inspector lists under the id for what this page put there, as (label, value)
    /// rows; empty when it knows nothing more.
    #[allow(clippy::type_complexity)]
    pub facts: Option<fn(&State) -> Vec<(String, String)>>,
    /// What the Inspector draws under the facts for what this page put there (Network: a
    /// Program's graph and Destinations; Duplicates' Keep); `None` draws nothing more.
    pub inspector_body: Option<fn(&State, &Palette) -> El>,
}

impl PageDef {
    pub fn rail_label(&self) -> &'static str {
        self.rail.unwrap_or(self.title)
    }
}

/// A heading in the rail that pages sit under.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RailGroup {
    Files,
    Performance,
}

impl RailGroup {
    pub fn label(self) -> &'static str {
        match self {
            RailGroup::Files => "Files",
            RailGroup::Performance => "Performance",
        }
    }
}

/// Every page, in the rail's order. Overview first; Work and Settings sit at the rail's foot.
pub const PAGES: &[PageDef] = &[
    overview::PAGE,
    browse::PAGE,
    cleaner::PAGE,
    duplicates::PAGE,
    performance::PAGE,
    network::PAGE,
    apps::PAGE,
    work::PAGE,
    settings::PAGE,
];

/// The page's entry in [`PAGES`].
pub fn def(page: Page) -> &'static PageDef {
    PAGES
        .iter()
        .find(|d| d.page == page)
        .expect("every Page is in PAGES (checked by a test)")
}

/// For pages the rail always shows.
pub fn always(_: &State) -> bool {
    true
}

/// The body of a page that is not built in this window yet: its title and a line naming it.
pub fn placeholder(page: &PageDef, p: &Palette) -> El {
    use crate::{theme, widgets};
    rune::col()
        .key(format!("page/{}", page.page.name()))
        .w_full()
        .gap(theme::GAP)
        .child(widgets::page_title(page.title, p))
        .child(widgets::caption(&format!("{} is not built in this window yet.", page.title), p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_one_entry() {
        for page in Page::ALL {
            assert_eq!(PAGES.iter().filter(|d| d.page == page).count(), 1, "{}", page.name());
        }
        assert_eq!(PAGES.len(), Page::ALL.len());
    }
}
