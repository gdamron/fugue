//! Requests that wait past their condition or an edit: for their
//! generation, an offset still to run, an install that removes what they
//! read, and an edit that never lands.

use super::*;

/// Request `id`, `samples` after module 0's next edge.
fn delayed(id: u64, samples: u32) -> Request {
    let edge = Condition::all(&[Predicate::edges(0, 0, 1)]).unwrap();
    let mut request = request(id, edge.parts());
    request.when = When::Condition(edge.delayed(samples));
    request
}

/// Plays the segment of 64 at 64, `installed` running, and returns the
/// first sample a request is due on past its start.
fn play_second_segment(
    conditions: &mut Conditions,
    host: &mut Host,
    store: &mut PendingStore,
    installed: u64,
) -> Option<u64> {
    host.segment(64);
    conditions.start(64, installed, host, &mut store.outcomes);
    host.compute(0, 128);
    conditions.read(installed, Some(TARGET), host, &store.outcomes.chains);
    conditions.apply_due(installed, Some(TARGET), 64, host, store)
}

#[test]
fn a_held_condition_counts_from_its_generation_s_first_segment() {
    let (mut store, outcomes) = store();
    let (mut conditions, slots) = table(4);
    let mut host = Host::new(vec![gate(&[10, 70], 128)]);
    let mut held = request(1, &[Predicate::edges(0, 0, 1)]);
    held.target.generation = INSTALLED + 1;
    insert(&mut conditions, &slots, held, &mut store);
    assert!(play_ordered(&mut conditions, &mut host, &mut store, 0, 64).is_empty());
    // The edge at 10 came before its generation: the one at 70 counts.
    let due = play_second_segment(&mut conditions, &mut host, &mut store, INSTALLED + 1);
    assert_eq!(due, Some(70));
    assert!(log(&outcomes).is_empty());
}

#[test]
fn a_delayed_request_applies_its_offset_after_the_condition_is_met() {
    let (mut store, outcomes) = store();
    let (mut conditions, slots) = table(4);
    let mut host = Host::new(vec![gate(&[30], 128)]);
    insert(&mut conditions, &slots, delayed(1, 50), &mut store);
    assert_eq!(conditions.next_due(INSTALLED, 0), None);
    play_ordered(&mut conditions, &mut host, &mut store, 0, 64);
    assert!(log(&outcomes).is_empty());
    assert_eq!(conditions.next_due(INSTALLED, 64), Some(80));
    assert_eq!(conditions.next_due(INSTALLED + 1, 64), None);
    let splits = play_ordered(&mut conditions, &mut host, &mut store, 64, 64);
    assert_eq!(splits, [80]);
    assert_eq!(log(&outcomes), [(1, Outcome::Applied { at: 80 })]);
}

#[test]
fn a_met_condition_outlives_the_module_it_read() {
    let (mut store, outcomes) = store();
    let (mut conditions, slots) = table(4);
    let mut host = Host::new(vec![gate(&[30], 128)]);
    for (id, samples) in [(1, 50), (2, 0)] {
        let mut waiting = delayed(id, samples);
        // The second starts in the generation the module leaves with.
        waiting.target.generation = INSTALLED + id - 1;
        insert(&mut conditions, &slots, waiting, &mut store);
    }
    play_ordered(&mut conditions, &mut host, &mut store, 0, 64);
    conditions.remap(INSTALLED + 2, &mut store.outcomes, |_, module| {
        (module != 0).then_some(module)
    });
    let gone = Outcome::Refused(Refusal::SourceGone);
    assert_eq!(log(&outcomes), [(2, gone)]);
    assert_eq!(conditions.next_due(INSTALLED + 2, 64), Some(80));
}

#[test]
fn what_waits_on_a_cancelled_edit_is_refused_at_the_next_segment() {
    let (mut store, outcomes) = store();
    let (mut conditions, slots) = table(4);
    let mut host = Host::new(vec![vec![0.0; 128]]);
    for (id, on) in [(2, 1), (3, 9)] {
        let waits = request(id, &[Predicate::Applied(RequestId(on))]);
        insert(&mut conditions, &slots, waits, &mut store);
    }
    play_ordered(&mut conditions, &mut host, &mut store, 0, 64);
    slots.cancel(RequestId(1));
    play_ordered(&mut conditions, &mut host, &mut store, 64, 64);
    let broken = Outcome::Refused(Refusal::ChainBroken);
    assert_eq!(log(&outcomes), [(2, broken)]);
    assert_eq!((conditions.len(), slots.taken()), (1, 1));
}
