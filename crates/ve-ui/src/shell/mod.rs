//! The shell every page sits in: title bar with the Query, rail, the page, Inspector, Timeline
//! dock and status strip (ADR-0015).

use rune::{Cx, El, col, row};

use crate::pages;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::trace;

mod dock;
mod inspector;
mod rail;
pub mod strip;
pub mod titlebar;

/// The window's view.
pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let p = Palette::of(theme::is_dark(s.theme, cx.system_dark()));
    if s.settings.settings.reduce_motion {
        cx.reduced_motion(true);
    }
    let def = pages::def(s.page);
    trace::showing(def.page.name());
    let page = col()
        .key("page")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .padding(theme::PAD)
        .gap(theme::GAP)
        .child((def.view)(s, cx, &p));
    col()
        .key("shell")
        .w_full()
        .h_full()
        .fill(p.ground)
        .child(titlebar::view(s, cx, &p))
        .child(
            row()
                .key("body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(rail::view(s, &p))
                .child(page)
                .child(inspector::view(s, &p)),
        )
        .child(dock::view(s, &p))
        .child(strip::view(s, &p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Reading, Stage};
    use rune::{Env, Runtime};

    fn runtime(state: State, dark: bool) -> Runtime<State> {
        let mut rt = Runtime::new(
            state,
            view,
            theme::WINDOW,
            Env {
                system_dark: dark,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        rt
    }

    fn idle() -> State {
        State {
            reading: Reading {
                stage: Stage::Idle,
                oldest_synced: Some(Some(100)),
                now: 160,
                entries: 7,
                ..Reading::default()
            },
            ..State::default()
        }
    }

    #[test]
    fn idle_strip_draws_last_synced_first_with_no_divider_before_it() {
        for dark in [false, true] {
            let rt = runtime(idle(), dark);
            let strip = rt.presented("strip").expect("strip drawn").0;
            let first = rt.presented("strip/item/0").expect("first item drawn").0;
            assert!(first[0] - strip[0] <= theme::PAD + 0.5, "{first:?} in {strip:?}");
            assert!(rt.presented("strip/divider/0").is_none());
            assert!(rt.a11y_json().contains("Last synced 1 min ago"));
        }
    }

    #[test]
    fn every_page_draws_inside_the_shell() {
        for def in pages::PAGES {
            let rt = runtime(State { page: def.page, ..idle() }, false);
            assert!(rt.presented(&format!("page/{}", def.page.name())).is_some(), "{}", def.title);
            for part in ["titlebar", "rail", "inspector", "dock", "strip", "query"] {
                assert!(rt.presented(part).is_some(), "{part} on {}", def.title);
            }
        }
    }
}
