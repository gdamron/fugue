//! Which frozen lock, if any, governs this thread's package resolution.
//!
//! The governing lock is the running session's: a host changes it with
//! [`govern`] only when a load or reload commits. A candidate is built under
//! its own lock with [`govern_here`], which governs only the calling thread,
//! so the session's other threads (its scripts) keep the session's lock until
//! the candidate commits, and keep it for good if the candidate is refused.
//! A reload under another policy than its running graph was built under
//! rebuilds what may hold package content instead of keeping it (see
//! [`changes_policy`]): bytes a module loaded under the graph's policy were
//! never verified against the reload's.
//!
//! Resolution is control-thread work (asset loads decode and resample off the
//! audio thread), so the governing slot is a plain lock.

use std::cell::RefCell;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

use super::FrozenLock;

/// The lock a frozen session's resolutions are governed by: `None` for none.
pub type Governance = Option<Arc<FrozenLock>>;

#[cfg(not(test))]
static GOVERNING: RwLock<Governance> = RwLock::new(None);

#[cfg(test)]
thread_local! {
    /// The session's slot in a unit test: each test thread is a session of
    /// its own, so tests run in parallel without governing each other. A
    /// thread a test starts joins its session with [`test_session`].
    static GOVERNING: RefCell<Arc<RwLock<Governance>>> = RefCell::default();
}

/// Runs `body` with the session's slot.
fn with_session<T>(body: impl FnOnce(&RwLock<Governance>) -> T) -> T {
    #[cfg(not(test))]
    return body(&GOVERNING);
    #[cfg(test)]
    body(&test_session::current())
}

thread_local! {
    /// The lock governing this thread's resolutions while it builds a
    /// candidate ([`govern_here`]), in place of the session's.
    static HERE: RefCell<Option<Governance>> = const { RefCell::new(None) };
}

/// Makes `lock` the lockfile that governs the running session's package
/// resolution in this process (`None`: nothing governs), returning the one
/// it replaces. A host calls it when a load or reload commits.
pub fn govern(lock: Governance) -> Governance {
    with_session(|session| {
        let mut slot = session.write().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *slot, lock)
    })
}

/// Runs `body` with `lock` governing the resolutions this thread makes, and
/// only this thread's: a candidate document builds under its own lock while
/// the running session, its scripts included, keeps the session's.
pub fn govern_here<T>(lock: Governance, body: impl FnOnce() -> T) -> T {
    let _restore = Restore(HERE.with(|here| here.borrow_mut().replace(lock)));
    body()
}

/// Gives this thread back the lock that governed it before, when dropped.
struct Restore(Option<Governance>);

impl Drop for Restore {
    fn drop(&mut self) {
        HERE.with(|here| *here.borrow_mut() = self.0.take());
    }
}

/// The lockfile that governs package resolution on this thread now, if any:
/// the candidate's while [`govern_here`] builds one, otherwise the session's.
pub fn governing() -> Governance {
    if let Some(here) = HERE.with(|here| here.borrow().clone()) {
        return here;
    }
    with_session(|session| {
        let slot = session.read().unwrap_or_else(PoisonError::into_inner);
        slot.clone()
    })
}

/// Checks bytes a load read from `path` (a document, a JSON asset, a sample
/// pack sidecar) against the lockfile that governs this thread: when `path`
/// lies in a package it locks, they must be the bytes verified for that file
/// of the locked version. Anything else passes.
pub(crate) fn check_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let Some(lock) = governing() else {
        return Ok(());
    };
    let Some(expected) = lock.expected_digest(path) else {
        return Ok(());
    };
    if crate::hex::lower_hex(&Sha256::digest(bytes)) != expected? {
        return Err(lock.changed(&path.display()));
    }
    Ok(())
}

/// Whether what this thread builds now (a candidate under [`govern_here`],
/// else under the session's lock) is governed otherwise than `built_under`,
/// the lock a running graph was built under: another lockfile or none, or
/// other locked content. What that graph's modules hold was then loaded
/// under another policy, and a reload keeps none of them that may hold
/// package content. The graph's own lock, not the session's: a timed
/// reload's graph is adopted before the host makes its lock the session's.
pub(crate) fn changes_policy(built_under: &Governance) -> bool {
    !same_governance(&governing(), built_under)
}

/// Whether `a` and `b` govern alike: the same lock, or the same lockfile
/// over the same packages dir, or neither governed.
pub(crate) fn same_governance(a: &Governance, b: &Governance) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.same_policy(b),
        _ => false,
    }
}

/// Test-only: runs `body` with `lock` governing this test's session, then
/// gives the session back the lock it had.
#[cfg(test)]
pub(crate) fn with_governing(lock: FrozenLock, body: impl FnOnce()) {
    struct Previous(Governance);
    impl Drop for Previous {
        fn drop(&mut self) {
            govern(self.0.take());
        }
    }
    let _previous = Previous(govern(Some(Arc::new(lock))));
    body();
}

/// A unit test's session (see [`GOVERNING`]).
#[cfg(test)]
pub(super) mod test_session {
    use super::{Governance, GOVERNING};
    use std::sync::{Arc, RwLock};

    /// This thread's session.
    pub(crate) fn current() -> Arc<RwLock<Governance>> {
        GOVERNING.with(|session| session.borrow().clone())
    }

    /// Makes `session`, another thread's, this thread's too.
    pub(crate) fn join(session: Arc<RwLock<Governance>>) {
        GOVERNING.with(|own| *own.borrow_mut() = session);
    }
}
