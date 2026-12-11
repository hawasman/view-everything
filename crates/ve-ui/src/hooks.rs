//! The window's `AppSpec::setup` and `AppSpec::poll`: one dispatcher each, so every part that
//! needs one (the tables, later pages) adds one line here instead of taking the slot.

use rune::{Tx, Waker};

use crate::state::State;
use crate::table;

/// Once at startup, with the waker other threads call when they have something to show.
pub fn setup(_: &mut State, waker: Waker) {
    table::setup(waker);
}

/// At the start of every frame. Returns whether state changed.
pub fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    crate::pages::cleaner::poll(s);
    table::poll(s, tx)
}
