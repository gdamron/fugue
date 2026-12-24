//! Marks the audio thread so debug builds catch work that must never run
//! there, and release builds can refuse it.
//!
//! `SignalGraph::process_block` runs inside an [`AudioThreadScope`], a
//! thread-local flag set and cleared with a plain store. Two kinds of check
//! panic in debug builds and are compiled out of release builds:
//!
//! - dropping a request payload (`crate::payload`), which must be retired
//!   to a control thread instead;
//! - control-only entry points ([`debug_assert_control_thread`]): creating
//!   or freeing a request queue, resolving a request's target under the
//!   publisher lock, or taking a [`ControlLock`]. A module's `process()`
//!   reaching one would risk a dropout.
//!
//! The flag itself is kept in release builds too, for the few places that
//! can decline to do control-only work instead of panicking (see
//! [`on_audio_thread`]): a held submission (`control_request::backlog`)
//! refuses rather than take a lock or allocate.

use std::marker::PhantomData;
use std::sync::{LockResult, Mutex, MutexGuard, TryLockResult};

thread_local! {
    static ON_AUDIO_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the current thread as the audio thread until dropped. Saves and
/// restores the previous state, so scopes nest. Never allocates.
#[must_use = "the scope ends when this value is dropped"]
pub(crate) struct AudioThreadScope {
    outer: bool,
    /// Tied to the thread whose flag it set.
    _not_send: PhantomData<*const ()>,
}

impl AudioThreadScope {
    #[inline]
    pub(crate) fn enter() -> Self {
        Self {
            outer: ON_AUDIO_THREAD.with(|flag| flag.replace(true)),
            _not_send: PhantomData,
        }
    }
}

impl Drop for AudioThreadScope {
    #[inline]
    fn drop(&mut self) {
        ON_AUDIO_THREAD.with(|flag| flag.set(self.outer));
    }
}

/// Whether the current thread is inside an [`AudioThreadScope`] and not
/// already unwinding. A thread-local read and an atomic load, in release
/// builds too.
#[inline]
pub(crate) fn on_audio_thread() -> bool {
    ON_AUDIO_THREAD.try_with(std::cell::Cell::get) == Ok(true) && !std::thread::panicking()
}

/// Panics in debug builds when control-only code (`what`) runs inside an
/// [`AudioThreadScope`]. Call it first thing in every control-only entry
/// point.
#[inline]
pub(crate) fn debug_assert_control_thread(what: &str) {
    if cfg!(debug_assertions) && on_audio_thread() {
        panic!("{what} called on the audio thread: it is control-only");
    }
}

/// A lock only control threads take, around module state the audio thread
/// never reads (a scheduler's written schedule, an agent's prompt). Taking
/// it inside an [`AudioThreadScope`] panics in debug builds, so a module
/// whose `process()` reaches one fails its tests instead of risking a
/// dropout. Module control state never sits behind a bare `std::sync`
/// lock: see `crate::modules::lock_scan_tests`.
#[derive(Default)]
pub(crate) struct ControlLock<T>(Mutex<T>);

impl<T> ControlLock<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self(Mutex::new(value))
    }

    /// Takes the lock, as [`Mutex::lock`] does. Control threads only.
    pub(crate) fn lock(&self) -> LockResult<MutexGuard<'_, T>> {
        debug_assert_control_thread("taking a control lock");
        self.0.lock()
    }

    /// Takes the lock if no other thread holds it, as [`Mutex::try_lock`]
    /// does. It never waits, so any thread may call it.
    pub(crate) fn try_lock(&self) -> TryLockResult<MutexGuard<'_, T>> {
        self.0.try_lock()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_nest_and_restore() {
        assert!(!on_audio_thread());
        let outer = AudioThreadScope::enter();
        let inner = AudioThreadScope::enter();
        drop(inner);
        assert!(on_audio_thread());
        drop(outer);
        assert!(!on_audio_thread());
    }

    #[test]
    fn a_control_lock_is_taken_off_the_audio_thread_and_only_tried_on_it() {
        let lock = ControlLock::new(1);
        *lock.lock().unwrap() += 1;
        let _scope = AudioThreadScope::enter();
        assert_eq!(*lock.try_lock().unwrap(), 2);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "taking a control lock called on the audio thread")]
    fn taking_a_control_lock_on_the_audio_thread_panics() {
        let lock = ControlLock::new(1);
        let _scope = AudioThreadScope::enter();
        drop(lock.lock());
    }
}
