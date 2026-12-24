//! [`super`]'s items as loom models them, for the crate's loom tests.
//!
//! The atomics close a gap in loom's partial-order reduction: loom
//! remembers only the *last* access to an atomic, so when thread A loads
//! one and thread B then loads and stores it, B's store is checked against
//! its own load only, and the schedule where B's store precedes A's load is
//! never explored. That is exactly the queues' pattern (each side loads a
//! counter or a slot's `seq`, then stores it), and without this no model
//! explores a `pop` that sees a concurrent push, so weakening any ordering
//! passes.

pub(crate) use loom::cell::UnsafeCell;
pub(crate) use loom::sync::atomic::{AtomicBool, AtomicU32, Ordering};
pub(crate) use loom::sync::{Arc, Mutex};
pub(crate) use loom::thread::{yield_now, yield_now as spin_loop};

/// The audio-thread scope is not modeled.
pub(crate) fn debug_assert_control_thread(_what: &str) {}

/// loom's atomic, with every access also made a `Relaxed` RMW of a shadow
/// atomic, so loom treats any two accesses as dependent and explores both
/// of their orders (see the module docs). `Relaxed` RMWs create no
/// happens-before edge, and the value's own semantics are untouched, so
/// this adds schedules without hiding any race.
macro_rules! shadowed {
    ($name:ident, $int:ty) => {
        #[derive(Default)]
        pub(crate) struct $name {
            value: loom::sync::atomic::$name,
            shadow: loom::sync::atomic::AtomicU64,
        }

        impl $name {
            pub(crate) fn new(value: $int) -> Self {
                Self {
                    value: loom::sync::atomic::$name::new(value),
                    shadow: loom::sync::atomic::AtomicU64::new(0),
                }
            }

            fn conflict(&self) {
                self.shadow.fetch_add(1, Ordering::Relaxed);
            }

            pub(crate) fn load(&self, order: Ordering) -> $int {
                self.conflict();
                self.value.load(order)
            }

            pub(crate) fn store(&self, value: $int, order: Ordering) {
                self.conflict();
                self.value.store(value, order);
            }
        }
    };
}

shadowed!(AtomicU64, u64);
shadowed!(AtomicUsize, usize);

impl AtomicU64 {
    pub(crate) fn fetch_add(&self, value: u64, order: Ordering) -> u64 {
        self.conflict();
        self.value.fetch_add(value, order)
    }

    pub(crate) fn fetch_xor(&self, value: u64, order: Ordering) -> u64 {
        self.conflict();
        self.value.fetch_xor(value, order)
    }

    pub(crate) fn compare_exchange(
        &self,
        current: u64,
        new: u64,
        success: Ordering,
        failure: Ordering,
    ) -> Result<u64, u64> {
        self.conflict();
        self.value.compare_exchange(current, new, success, failure)
    }
}
