//! Whether this thread is running a warm-up (see `super`).

use std::cell::Cell;

thread_local! {
    static WARMING: Cell<bool> = const { Cell::new(false) };
}

/// Marks the renders on this thread, until dropped, as a warm-up: frames
/// already past, run again silently. No module takes its automation and no
/// automation wakes an instance nested in the one warming up; both wait for
/// the block that woke it. Scopes nest. Never allocates.
#[must_use = "the scope ends when this value is dropped"]
pub(in crate::invention::development) struct WarmingScope {
    outer: bool,
}

impl WarmingScope {
    pub(in crate::invention::development) fn enter() -> Self {
        Self {
            outer: WARMING.with(|warming| warming.replace(true)),
        }
    }
}

impl Drop for WarmingScope {
    fn drop(&mut self) {
        WARMING.with(|warming| warming.set(self.outer));
    }
}

/// Whether this thread is running a warm-up.
#[inline]
pub(in crate::invention::development) fn warming() -> bool {
    WARMING.with(Cell::get)
}
