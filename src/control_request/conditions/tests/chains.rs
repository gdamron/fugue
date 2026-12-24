//! Requests waiting on other requests: applying with one, after one, or
//! refused with one that will not apply.

use super::*;

#[test]
fn a_request_waiting_on_another_applies_with_it() {
    let (mut store, outcomes) = store();
    let (mut conditions, slots) = table(4);
    let mut host = Host::new(vec![gate(&[30], 64)]);
    let first = request(1, &[Predicate::edges(0, 0, 1)]);
    let second = request(2, &[Predicate::Applied(RequestId(1))]);
    let third = request(3, &[Predicate::Applied(RequestId(2))]);
    insert(&mut conditions, &slots, first, &mut store);
    insert(&mut conditions, &slots, second, &mut store);
    insert(&mut conditions, &slots, third, &mut store);
    play_ordered(&mut conditions, &mut host, &mut store, 0, 64);
    let at_30 = Outcome::Applied { at: 30 };
    assert_eq!(log(&outcomes), [(1, at_30), (2, at_30), (3, at_30)]);
    assert_eq!(host.applied, [(TARGET, 30); 3]);
    assert_eq!(slots.taken(), 0);
}

#[test]
fn a_request_waiting_on_one_that_will_not_apply_is_refused() {
    let (mut store, outcomes) = store();
    let (mut conditions, slots) = table(4);
    let mut host = Host::new(vec![vec![0.0; 128]]);
    let waits = request(2, &[Predicate::Applied(RequestId(1))]);
    insert(&mut conditions, &slots, waits, &mut store);
    play_ordered(&mut conditions, &mut host, &mut store, 0, 64);
    let refused = Outcome::Refused(Refusal::Expired);
    store
        .outcomes
        .settle(request(1, &[Predicate::edges(0, 0, 1)]), refused);
    play_ordered(&mut conditions, &mut host, &mut store, 64, 64);
    let broken = Outcome::Refused(Refusal::ChainBroken);
    assert_eq!(log(&outcomes), [(1, refused), (2, broken)]);
}

#[test]
fn a_request_waiting_on_one_already_applied_applies_late() {
    let (mut store, outcomes) = store();
    let (mut conditions, slots) = table(4);
    let mut host = Host::new(vec![vec![0.0; 128]]);
    let applied = Outcome::Applied { at: 3 };
    store
        .outcomes
        .settle(request(1, &[Predicate::edges(0, 0, 1)]), applied);
    let waits = request(2, &[Predicate::Applied(RequestId(1))]);
    insert(&mut conditions, &slots, waits, &mut store);
    play_ordered(&mut conditions, &mut host, &mut store, 64, 64);
    let late = Outcome::AppliedLate { at: 64, due: 3 };
    assert_eq!(log(&outcomes), [(1, applied), (2, late)]);
}
