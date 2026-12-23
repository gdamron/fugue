//! What a render drops as it unwinds: kept for the graph, freed nowhere on
//! the way, and leaked past the room for it.

use std::panic::{catch_unwind, AssertUnwindSafe};

use super::*;
use crate::payload::{Payload, Shared};
use crate::test_support::ledger::{Ledger, Tracked};

/// Unwinds out of a render holding `held`.
fn unwind_render(held: impl Sized) {
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _scope = RenderScope::enter();
        let _held = held;
        panic!("a module failed");
    }));
    assert!(unwound.is_err());
}

/// How many values the thread set aside, dropping them.
fn taken() -> usize {
    take_caught().into_iter().flatten().count()
}

#[test]
fn what_an_unwinding_render_drops_is_kept_until_taken() {
    let ledger = Ledger::default();
    unwind_render((
        Payload::owned(Box::new(ledger.value(1))),
        Payload::new(ledger.value(2)),
        Shared::new(ledger.value(3)),
        RetireOnUnwind::new(Box::new(ledger.value(4))),
    ));
    assert!(ledger.dropped_ids().is_empty());
    assert_eq!(taken(), 4);
    assert_eq!(ledger.sorted_ids(), [1, 2, 3, 4]);
    assert_eq!(taken(), 0);
}

#[test]
fn values_past_the_room_for_them_are_leaked() {
    let ledger = Ledger::default();
    let held: Vec<Payload> = (0..=CAUGHT)
        .map(|id| Payload::new(ledger.value(id)))
        .collect();
    unwind_render(held);
    assert_eq!(taken(), CAUGHT);
    assert_eq!(ledger.sorted_ids(), (0..CAUGHT).collect::<Vec<_>>());
}

#[test]
fn a_panic_outside_a_render_drops_what_it_holds() {
    let ledger = Ledger::default();
    let held = RetireOnUnwind::new(Box::new(ledger.value(1)));
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _held = held;
        panic!("no render");
    }));
    assert!(unwound.is_err());
    assert_eq!(ledger.dropped_ids(), [1]);
    assert_eq!(taken(), 0);
}

#[test]
fn a_guard_in_a_render_that_does_not_panic_is_transparent() {
    let ledger = Ledger::default();
    let _scope = RenderScope::enter();
    let guard: RetireOnUnwind<Box<Tracked>> = RetireOnUnwind::new(Box::new(ledger.value(1)));
    assert_eq!(guard.id, 1);
    let value = guard.into_inner();
    assert!(ledger.dropped_ids().is_empty());
    drop(RetireOnUnwind::new(value));
    assert_eq!(ledger.dropped_ids(), [1]);
    assert_eq!(taken(), 0);
}
