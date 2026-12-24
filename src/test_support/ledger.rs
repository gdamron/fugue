//! Values that record where they are dropped, for tests of who frees what.

use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

/// Records which thread drops each [`Tracked`] value, in order.
#[derive(Clone, Default)]
pub(crate) struct Ledger(Arc<Mutex<Vec<(usize, ThreadId)>>>);

impl Ledger {
    pub(crate) fn value(&self, id: usize) -> Tracked {
        Tracked {
            id,
            ledger: self.clone(),
        }
    }

    pub(crate) fn drops(&self) -> Vec<(usize, ThreadId)> {
        self.0.lock().unwrap().clone()
    }

    pub(crate) fn dropped_ids(&self) -> Vec<usize> {
        self.drops().into_iter().map(|(id, _)| id).collect()
    }

    /// [`Self::dropped_ids`], where the order they drop in does not matter.
    pub(crate) fn sorted_ids(&self) -> Vec<usize> {
        let mut ids = self.dropped_ids();
        ids.sort_unstable();
        ids
    }
}

/// A value its [`Ledger`] hears dropped.
pub(crate) struct Tracked {
    pub(crate) id: usize,
    ledger: Ledger,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        let dropper = thread::current().id();
        self.ledger.0.lock().unwrap().push((self.id, dropper));
    }
}
