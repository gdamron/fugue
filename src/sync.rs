//! The atomics, cell and locks the crate's lock-free code (its queues, the
//! level meter) is built on: `std`'s, behind loom's API. The loom models
//! compile the same source files against `modeled` instead.

pub(crate) use std::hint::spin_loop;
pub(crate) use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
pub(crate) use std::sync::{Arc, Mutex};
pub(crate) use std::thread::yield_now;

pub(crate) use crate::audio_thread::debug_assert_control_thread;

#[cfg(test)]
pub(crate) mod modeled;

/// `std`'s `UnsafeCell` behind `loom::cell::UnsafeCell`'s closure API, so
/// a queue's slot accesses compile unchanged against loom, which checks
/// every one of them for data races.
pub(crate) struct UnsafeCell<T>(std::cell::UnsafeCell<T>);

impl<T> UnsafeCell<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(std::cell::UnsafeCell::new(value))
    }

    #[inline]
    pub(crate) fn with<R>(&self, f: impl FnOnce(*const T) -> R) -> R {
        f(self.0.get())
    }

    #[inline]
    pub(crate) fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
        f(self.0.get())
    }
}
