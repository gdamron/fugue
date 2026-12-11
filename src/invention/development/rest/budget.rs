//! How much warm-up the resting instances of one graph may owe at once.
//!
//! An instance that wakes runs its warm-up in the callback it wakes in
//! (see `super`), so instances woken together, by one gate or one chord,
//! add their warm-ups to that one callback. Each may be short, but the
//! sum is not: unbounded, enough voices woken at once would overrun the
//! audio callback and drop out. An instance goes to rest only while the warm-up
//! every resting instance of the graph owes, with its own, stays within
//! [`WARM_BUDGET`]; past it, it stays awake and costs what it costs
//! playing.
//!
//! Warm-up is counted in module-frames: the frames an instance replays
//! times the modules it replays them through, which is what it costs.
//! A callback here is one block the graph processes: a device buffer
//! longer than the graph's block is filled a block at a time, each with
//! its block's time and its own budget. A callback that processes no
//! frames (held by a pause) leaves what is owed as it was.
//!
//! What is owed is tallied afresh every callback, from the instances that
//! sleep through it, each once however many times it is processed (in
//! every segment a timed request splits the callback into, or sample by
//! sample in a feedback loop). An instance removed while it rests stops
//! owing with the next callback, whichever thread frees it. The room an
//! instance that wakes leaves is free only from the next callback, so
//! what wakes in one callback never owes more than the budget between
//! them. An instance a write wakes mid-callback, while instances inside it
//! rest on, may count them once more for that callback: room held back
//! for one callback, never the budget overrun. Which instances rest
//! depends only on the piece and the frame: the graph's process order
//! decides who is admitted first.
//!
//! Allocation-, lock- and free-free: a few `Cell`s and one atomic counter
//! on the audio thread.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

/// The most warm-up, in module-frames, the resting instances of one graph
/// may owe at once, set from a sweep on the native engine (M2 Pro,
/// 128-frame blocks at 48 kHz):
///
/// | Budget | Idle pads: idle / playing | 192 voices on one gate: wake block on / off |
/// |---|---|---|
/// | 9,216 | 0.84 | 0.445 / 0.372 ms (1.20) |
/// | 18,432 | 0.63 | 0.519 / 0.379 ms (1.37) |
/// | 27,648 | 0.03 | 0.565 / 0.389 ms (1.45) |
/// | 36,864 | 0.03 | 0.645 / 0.402 ms (1.61) |
/// | 73,728 | 0.03 | 0.825 / 0.424 ms (1.95) |
/// | none | 0.03 | 3.690 / 0.380 ms (9.72) |
///
/// The smallest measured that lets the four 16-voice pads of the idle bench
/// piece rest whole (they owe about 22,000), so the idle piece costs about
/// 3% of the playing one, while the worst wake measured, 192
/// oscillator-filter voices woken by one gate
/// (`tests/fixtures/resting/shared_gate.json`), costs 1.45 times its block
/// with resting off: 0.56 ms of a 2.67 ms callback. With none it overran
/// the callback.
pub(crate) const WARM_BUDGET: u64 = 27_648;

/// What the resting instances owe, for the callback being processed.
#[derive(Clone, Copy)]
struct Owed {
    /// Which scope this is: an instance charged in it is not charged again.
    scope: u64,
    /// Owed through the last callback: every instance that slept through
    /// it.
    last: u64,
    /// Owed through this callback so far.
    tally: u64,
    /// Owed by the instances that went to rest in this callback.
    admitted: u64,
}

thread_local! {
    static OWED: Cell<Owed> = const {
        Cell::new(Owed { scope: 0, last: 0, tally: 0, admitted: 0 })
    };
}

/// The last scope entered on any thread: a graph moved to another render
/// thread never meets a scope it was charged in. Scopes count from 1, so
/// an instance never charged holds 0.
static SCOPES: AtomicU64 = AtomicU64::new(0);

/// Counts what the resting instances owe through one callback a graph
/// processes, from what they owed through the last, until dropped; scopes
/// nest. Never allocates.
#[must_use = "the scope ends when this value is dropped"]
pub(crate) struct WarmBudgetScope {
    outer: Owed,
}

impl WarmBudgetScope {
    /// Starts a callback whose last one ended owing `last`.
    pub(crate) fn enter(last: u64) -> Self {
        let scope = SCOPES.fetch_add(1, Ordering::Relaxed) + 1;
        #[cfg(test)]
        ENTERED.with(|entered| entered.set(entered.get() + 1));
        let block = Owed {
            scope,
            last,
            tally: 0,
            admitted: 0,
        };
        Self {
            outer: OWED.with(|owed| owed.replace(block)),
        }
    }

    /// What the resting instances owe through the callback so far: what
    /// the next callback starts from.
    pub(crate) fn owed(&self) -> u64 {
        OWED.with(|owed| owed.get().tally)
    }

    /// What the instances that went to rest in the callback so far owe.
    pub(crate) fn admitted(&self) -> u64 {
        OWED.with(|owed| owed.get().admitted)
    }
}

impl Drop for WarmBudgetScope {
    fn drop(&mut self) {
        OWED.with(|owed| owed.set(self.outer));
    }
}

/// A resting instance sleeps through the callback owing `owed`, once:
/// `charged` holds the scope it was last charged in.
pub(super) fn owe(owed: u64, charged: &mut u64) {
    OWED.with(|cell| {
        let mut now = cell.get();
        if *charged == now.scope {
            return;
        }
        *charged = now.scope;
        now.tally = now.tally.saturating_add(owed);
        cell.set(now);
    });
}

/// Whether an instance may go to rest owing `own` more than the instances
/// inside it already do: what was owed through the last callback, what
/// this callback has admitted, and `own` stay within the budget. Admits
/// it if so, charged for this callback: the instances inside it were
/// charged as they slept.
pub(super) fn admit(own: u64, charged: &mut u64) -> bool {
    OWED.with(|cell| {
        let mut now = cell.get();
        let total = now.last.saturating_add(now.admitted).saturating_add(own);
        if own > 0 && total > WARM_BUDGET {
            return false;
        }
        *charged = now.scope;
        now.admitted += own;
        now.tally = now.tally.saturating_add(own);
        cell.set(now);
        true
    })
}

/// How many budget scopes this thread has entered: one a callback.
#[cfg(test)]
pub(crate) fn scopes_entered() -> u64 {
    ENTERED.with(Cell::get)
}

#[cfg(test)]
thread_local! {
    /// Budget scopes this thread has entered, read by `scopes_entered`.
    static ENTERED: Cell<u64> = const { Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instances_are_admitted_until_the_budget_is_owed() {
        let scope = WarmBudgetScope::enter(WARM_BUDGET - 100);
        assert!(admit(60, &mut 0));
        assert!(!admit(60, &mut 0), "past the budget");
        assert!(admit(0, &mut 0), "resting with no warm-up owes nothing");
        owe(WARM_BUDGET, &mut 0);
        assert_eq!(scope.owed(), WARM_BUDGET + 60);
        drop(scope);
        // The next callback starts from what was owed through this one.
        let _next = WarmBudgetScope::enter(WARM_BUDGET + 60);
        assert!(!admit(1, &mut 0));
    }

    #[test]
    fn an_instance_owes_once_a_callback_however_often_it_sleeps() {
        let mut charged = 0;
        let scope = WarmBudgetScope::enter(0);
        assert!(admit(100, &mut charged));
        // In a later segment of the same callback, and sample by sample.
        for _ in 0..128 {
            owe(100, &mut charged);
        }
        assert_eq!(scope.owed(), 100, "admitted, then slept: charged once");
        drop(scope);
        let next = WarmBudgetScope::enter(100);
        for _ in 0..128 {
            owe(100, &mut charged);
        }
        assert_eq!(next.owed(), 100);
    }

    #[test]
    fn a_graph_moved_to_a_new_thread_is_charged_there() {
        let mut charged = 0;
        for _ in 0..2 {
            let owed = std::thread::scope(|threads| {
                let charged = &mut charged;
                let render = threads.spawn(move || {
                    let scope = WarmBudgetScope::enter(0);
                    owe(100, charged);
                    scope.owed()
                });
                render.join().unwrap()
            });
            assert_eq!(owed, 100, "charged on each new thread");
        }
    }

    #[test]
    fn an_instance_that_stops_owing_frees_its_share_a_callback_later() {
        let first = WarmBudgetScope::enter(0);
        owe(WARM_BUDGET, &mut 0);
        let owed = first.owed();
        drop(first);
        let second = WarmBudgetScope::enter(owed);
        assert!(
            !admit(1, &mut 0),
            "its room is not free in the callback it leaves"
        );
        // Removed, or woken, it no longer sleeps, so owes nothing here.
        let owed = second.owed();
        drop(second);
        let _third = WarmBudgetScope::enter(owed);
        assert!(admit(1, &mut 0));
    }
}
