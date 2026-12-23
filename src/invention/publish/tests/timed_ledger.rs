//! The ledger of recent timed edits: what each reads as while its outcome
//! is lost, late or forgotten.

use crate::control_request::{Outcome, RequestId};
use crate::invention::publish::timed_status::Ledger;
use crate::invention::publish::{CancelCause, EditState};

/// A cancel reaching an edit already known expired, its publication not
/// yet freed, leaves it reported expired.
#[test]
fn an_expired_edit_is_never_reported_cancelled() {
    use crate::control_request::{Outcome, Refusal};
    use crate::invention::publish::timed_status::Ledger;
    let mut ledger = Ledger::default();
    let id = RequestId(7);
    ledger.queued(id, None, None);
    ledger.outcome(id, Outcome::Refused(Refusal::Expired));
    ledger.cancelled(id, CancelCause::Commit);
    assert_eq!(ledger.status(id).unwrap().state, EditState::Expired);
}

/// A lost outcome may still turn up: the edit is reported lost, then as
/// what became of it.
#[test]
fn a_lost_edit_is_corrected_once_its_outcome_turns_up() {
    let (first, waiting) = (RequestId(1), RequestId(2));
    let mut ledger = Ledger::default();
    ledger.queued(first, Some(64), None);
    ledger.queued(waiting, Some(128), None);
    ledger.take_changes();
    let states = |ledger: &mut Ledger| {
        let changes = ledger.take_changes().into_iter();
        changes
            .map(|edit| (edit.id, edit.state))
            .collect::<Vec<_>>()
    };

    ledger.lost(Some(waiting));
    assert_eq!(states(&mut ledger), [(first, EditState::Lost)]);
    ledger.outcome(first, Outcome::Applied { at: 64 });
    assert_eq!(states(&mut ledger), [(first, EditState::Landed)]);
}
