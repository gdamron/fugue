//! Requests on a clock's grid, once and repeating: which beat is next, one
//! application a sample, and when a repeat ends.

use super::*;

/// Request `id` to module 1 at a grid on clock 0.
fn on_grid(id: u64, every: f32, offset: f32, repeat: bool) -> Request {
    let mut request = request(id, 1, 0.0);
    request.when = When::Beat(BeatTime {
        clock: 0,
        spec: BeatSpec::Grid {
            every,
            offset,
            repeat,
        },
        ramp: None,
    });
    request
}

#[test]
fn the_next_grid_beat_is_strictly_past_the_position() {
    assert_eq!(grid_after(BEFORE_START, 4.0, 0.0), 0.0);
    assert_eq!(grid_after(0.0, 4.0, 0.0), 4.0);
    assert_eq!(grid_after(3.99, 4.0, 0.0), 4.0);
    assert_eq!(grid_after(4.0, 4.0, 1.5), 5.5);
    assert_eq!(grid_after(6.0, 4.0, 1.5), 9.5);
    assert_eq!(grid_after(6.0, 2.0, -0.5), 7.5);
    assert_eq!(grid_after(0.1, 0.75, 0.0), 0.75);
    for from in (0..2_000).map(|n| n as f64 * 0.0371) {
        let next = grid_after(from, 0.3, 0.1);
        assert!(next > from && next - 0.3 <= from, "{from} -> {next}");
    }
}

#[test]
fn a_grid_no_clock_reaches_or_a_repeating_payload_is_refused() {
    let invalid = [
        (0.0, 0.0),
        (-1.0, 0.0),
        (f32::INFINITY, 0.0),
        (1.0, f32::NAN),
    ];
    for (every, offset) in invalid {
        let request = on_grid(1, every, offset, false);
        assert_eq!(
            Watches::check(&request),
            Err(Refusal::Invalid),
            "{every} {offset}"
        );
    }
    assert_eq!(Watches::check(&on_grid(1, 0.25, -3.0, true)), Ok(()));
    // A repeat finer than a 256th note is refused; once, it is not.
    let step = MIN_REPEAT_STEP;
    assert_eq!(Watches::check(&on_grid(1, step, 0.0, true)), Ok(()));
    let fine = on_grid(1, step / 2.0, 0.0, true);
    assert_eq!(Watches::check(&fine), Err(Refusal::Invalid));
    assert_eq!(Watches::check(&on_grid(1, step / 2.0, 0.0, false)), Ok(()));
    let mut payload = on_grid(1, 1.0, 0.0, true);
    payload.value = RequestValue::Payload(crate::payload::Payload::new(vec![0.0f32; 4]));
    assert_eq!(Watches::check(&payload), Err(Refusal::Unsupported));
}

#[test]
fn a_repeating_grid_applies_once_a_sample_and_stays() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(on_grid(7, 1.0, 0.0, true), 0, &mut store.outcomes);
    // A clock covering two beats a sample still applies once a sample.
    let mut host = Host::at(0.5, 2.0);
    let pass = watches.pass(10, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (true, None));
    let pass = watches.pass(10, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (false, Some(1)));
    assert_eq!(log(&outcomes), [(7, Outcome::Applied { at: 10 })]);
    assert_eq!(watches.len(), 1);
    // It applies again at the next sample, settled already: no outcome.
    host.play(1);
    let pass = watches.pass(11, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (true, None));
    assert_eq!(host.applied, [1, 1]);
    assert!(log(&outcomes).is_empty());
}

#[test]
fn a_repeat_applies_once_a_sample_where_its_grid_stands_still() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(on_grid(7, 1.0, 0.0, true), 0, &mut store.outcomes);
    // Past 2^53 a beat's step rounds away: the next grid beat is the
    // position itself, every sample.
    let mut host = Host::at(1.0e17, 1.0);
    let mut passes = 0;
    while watches.pass(5, INSTALLED, &mut host, &mut store.outcomes).0 {
        passes += 1;
        assert!(passes < 3, "the passes end");
    }
    assert_eq!(host.applied, [1]);
    assert_eq!(log(&outcomes), [(7, Outcome::Applied { at: 5 })]);
    watches.pass(6, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(host.applied, [1, 1], "and again at the next sample");
}

#[test]
fn a_tiny_step_far_along_applies_once_and_a_lost_clock_reaches_nothing() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(on_grid(7, 1.0e-9, 0.0, false), 0, &mut store.outcomes);
    watches.insert(request(8, 1, 1.0e-9), 0, &mut store.outcomes);
    let mut host = Host::at(1.0e17, 1.0);
    let mut passes = 0;
    while watches.pass(5, INSTALLED, &mut host, &mut store.outcomes).0 {
        passes += 1;
        assert!(passes < 3, "the passes end");
    }
    assert_eq!(host.applied, [1, 1]);
    assert!(watches.is_empty());
    let applied = Outcome::Applied { at: 5 };
    assert_eq!(log(&outcomes), [(7, applied), (8, applied)]);
    // A position that is no number is refused rather than waited on.
    watches.insert(request(9, 1, 1.0), 0, &mut store.outcomes);
    host.clock.position = f64::NAN;
    assert_eq!(
        watches.pass(6, INSTALLED, &mut host, &mut store.outcomes),
        (false, None)
    );
    assert_eq!(log(&outcomes), [(9, Outcome::Refused(Refusal::Invalid))]);
}

#[test]
fn a_repeat_that_applied_ends_silently_and_one_that_did_not_is_refused() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    for (id, generation) in [(1, INSTALLED), (2, INSTALLED - 1)] {
        let mut request = on_grid(id, 1.0, 0.0, true);
        request.expires = Some(50);
        request.target.generation = generation;
        watches.insert(request, 0, &mut store.outcomes);
    }
    let mut host = Host::at(0.9, 1.0 / 8.0);
    watches.pass(10, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(log(&outcomes), [(1, Outcome::Applied { at: 10 })]);
    // Its ttl runs out: it applied, so it ends without another outcome.
    watches.pass(51, INSTALLED, &mut host, &mut store.outcomes);
    assert!(log(&outcomes).is_empty());
    // The other never applied: its clock going away refuses it.
    watches.remap(INSTALLED, &mut store.outcomes, |_, _, _| None);
    let gone = Outcome::Refused(Refusal::TargetGone);
    assert_eq!(log(&outcomes), [(2, gone)]);
    assert!(watches.is_empty());
}

#[test]
fn a_grid_beat_passed_inside_a_segment_applies_late_once() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(on_grid(7, 2.0, 1.0, true), 0, &mut store.outcomes);
    let mut host = Host::at(0.0, 1.0 / 128.0);
    // Beat 1 is 128 samples away.
    let pass = watches.pass(0, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (false, Some(127)));
    // The clock raced past beats 1 and 3 inside the segment: beat 1
    // applies late, once, and the grid goes on from beat 5.
    host.clock.position = 3.5;
    let pass = watches.pass(127, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (true, None));
    let pass = watches.pass(127, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (false, Some(191)));
    let [(7, Outcome::AppliedLate { at: 127, due })] = log(&outcomes)[..] else {
        panic!("not applied late once");
    };
    assert!(due < 127);
    assert_eq!(host.dues, [due]);
}

#[test]
fn a_grid_follows_the_clock_s_new_beat_0_after_a_reset() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(on_grid(7, 4.0, 0.0, false), 0, &mut store.outcomes);
    let mut host = Host::at(2.0, 1.0 / 128.0);
    let pass = watches.pass(0, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (false, Some(255)));
    // Reset at 3: the next multiple of 4 is the new beat 0, at once.
    host.clock = Scripted::at(BEFORE_START, 1.0 / 128.0, 4);
    let pass = watches.pass(128, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (true, None));
    assert_eq!(log(&outcomes), [(7, Outcome::Applied { at: 128 })]);
}
