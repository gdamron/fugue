//! A pending store with the receiving end of its outcomes, as tests of the
//! control-request path start from.

use crate::control_request::{outcome_channel, Outcome, OutcomeReceiver, PendingStore};
use crate::payload::{RetireQueue, Retirer};

/// A store for `capacity` requests, whose channel holds `outcomes` before
/// it drops any and whose retirer holds a few payloads.
pub(crate) fn store_of(capacity: usize, outcomes: usize) -> (PendingStore, OutcomeReceiver) {
    let (sender, outcomes) = outcome_channel(outcomes);
    let retirer = Retirer::new(RetireQueue::with_capacity(4), 8);
    (PendingStore::new(capacity, retirer, sender), outcomes)
}

/// Every outcome received so far, by its request's id.
pub(crate) fn log(outcomes: &OutcomeReceiver) -> Vec<(u64, Outcome)> {
    std::iter::from_fn(|| outcomes.try_recv())
        .map(|(id, outcome, _)| (id.0, outcome))
        .collect()
}
