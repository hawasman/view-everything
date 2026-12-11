//! The window's `AppSpec::setup` and `AppSpec::poll`: one dispatcher each, so every part that
//! needs one (the tables, later pages) adds one line here instead of taking the slot.

use rune::{Tx, Waker};

use crate::state::State;
use crate::table;

/// Once at startup, with the waker other threads call when they have something to show.
pub fn setup(_: &mut State, waker: Waker) {
    crate::actions::setup(waker.clone());
    crate::pages::performance::setup(waker.clone());
    crate::pages::apps::setup(waker.clone());
    crate::pages::work::setup(waker.clone());
    table::setup(waker);
}

/// At the start of every frame. Returns whether state changed.
pub fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    crate::pages::cleaner::poll(s);
    crate::pages::duplicates::poll(s);
    let actions = crate::actions::poll(s);
    let browse = crate::pages::browse::poll(s, tx);
    let pages =
        crate::pages::performance::poll(s) | crate::pages::apps::poll(s) | crate::pages::work::poll(s) | crate::pages::network::poll(s);
    table::poll(s, tx) | actions | browse | pages
}
