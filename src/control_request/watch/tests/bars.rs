//! Requests on a clock's next bar line: where its meter puts it, on a
//! clock keeping none, and when the bar lines move before it.

use super::*;

/// Request `id` to module 1, on its clock's next bar line.
fn on_bar(id: u64) -> Request {
    let mut request = request(id, 1, 0.0);
    request.when = When::Beat(BeatTime {
        clock: 0,
        spec: BeatSpec::Bar,
        ramp: None,
    });
    request
}

/// A host at `position` beats, a beat every 128 samples, its clock in bars
/// of `bar` beats.
fn host(position: f64, bar: Option<f64>) -> Host {
    let mut host = Host::at(position, 1.0 / 128.0);
    host.clock.bar = bar;
    host
}

/// The samples a request on the next bar line waits in all, passing as the
/// drain does until it applies.
fn samples_to_bar(host: &mut Host) -> u64 {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(on_bar(1), 0, &mut store.outcomes);
    let mut now = 0;
    for _ in 0..8 {
        let (_, wait) = watches.pass(now, INSTALLED, host, &mut store.outcomes);
        let Some(wait) = wait else { break };
        host.play(wait);
        now += wait;
    }
    assert_eq!(log(&outcomes), [(1, Outcome::Applied { at: now })]);
    now
}

#[test]
fn a_bar_line_is_where_the_clock_s_meter_puts_it() {
    // From beat 1 to beat 3: the sample before is the 255th from here.
    assert_eq!(samples_to_bar(&mut host(1.0, Some(3.0))), 255);
    // Strictly past the position: a bar on from a bar line.
    assert_eq!(samples_to_bar(&mut host(3.0, Some(3.0))), 383);
}

#[test]
fn a_clock_without_a_meter_counts_bars_of_four_from_beat_0() {
    assert_eq!(samples_to_bar(&mut host(5.0, None)), 383);
}

#[test]
fn a_bar_line_that_moves_before_it_comes_is_looked_for_again() {
    let (mut store, outcomes) = store();
    let mut watches = Watches::new(4);
    watches.insert(on_bar(1), 0, &mut store.outcomes);
    let mut host = host(1.0, None);
    let pass = watches.pass(0, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (false, Some(383)));
    // Set to bars of 3 at beat 2, it waits for beat 3 rather than 4.
    host.play(128);
    (host.clock.bar, host.clock.meters) = (Some(3.0), 1);
    let pass = watches.pass(128, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (false, Some(127)));
    // Reset at beat 2.5: the clock's new beat 0 is a bar line, at once.
    host.clock.position = BEFORE_START;
    host.clock.beats_before = 3;
    let pass = watches.pass(192, INSTALLED, &mut host, &mut store.outcomes);
    assert_eq!(pass, (true, None));
    assert_eq!(log(&outcomes), [(1, Outcome::Applied { at: 192 })]);
}
