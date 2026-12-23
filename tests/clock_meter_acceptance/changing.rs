//! A meter set, changed, cleared or reset while the clock runs.

use super::*;

/// "Setting a meter on a clock that has none takes effect at once, counting
/// bars from the clock's last reset (beat 0)."
#[test]
fn a_meter_set_on_a_running_clock_without_one_counts_from_its_reset() {
    let rig = Rig::start(json!({}));
    rig.run_to(5.5);
    assert_eq!(rig.reading(), (0, 0, 0));
    rig.set("beats_per_bar", 4.0);
    rig.run_to(5.6);
    assert_eq!(rig.reading(), (2, 2, 4), "beat 5.5 is bar 2, beat 2 of 4");
    rig.run_to(8.5);
    assert_eq!(rig.reading(), (3, 1, 4));
    assert_eq!(rig.summary().bar, Some(3));
}

/// "A new meter written while the clock runs is adopted at the clock's next
/// bar line. Bars already played keep their numbers: after 2 bars of 4 and
/// then a change to 3, the bar after that is bar 3 and lasts 3 beats."
#[test]
fn a_changed_meter_is_adopted_at_the_next_bar_line_and_bars_keep_their_numbers() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(5.5);
    rig.set("beats_per_bar", 3.0);
    let mut seen = Vec::new();
    for half in 6..14 {
        rig.run_to(f64::from(half) + 0.5);
        seen.push((half, rig.summary()));
    }
    let got: Vec<_> = seen
        .iter()
        .map(|(beat, s)| {
            (
                *beat,
                s.bar.unwrap(),
                s.beat_in_bar.unwrap(),
                s.beats_per_bar.unwrap(),
            )
        })
        .collect();
    let expected = vec![
        (6, 2, 3, 4), // the rest of bar 2 is still 4 beats
        (7, 2, 4, 4),
        (8, 3, 1, 3), // bar 3 begins on the new meter
        (9, 3, 2, 3),
        (10, 3, 3, 3),
        (11, 4, 1, 3), // and lasts 3 beats
        (12, 4, 2, 3),
        (13, 4, 3, 3),
    ];
    assert_eq!(got, expected);
    assert_eq!(rig.number("beats_per_bar"), 3.0);
}

#[test]
fn of_two_meters_written_within_a_bar_the_last_is_adopted() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(5.5);
    rig.set("beats_per_bar", 3.0);
    rig.run_to(6.5);
    rig.set("beats_per_bar", 5.0);
    rig.run_to(7.5);
    assert_eq!(rig.reading(), (2, 4, 4), "bar 2 plays out on 4 beats");
    rig.run_to(12.5);
    assert_eq!(rig.reading(), (3, 5, 5), "bar 3 lasts 5 beats");
    rig.run_to(13.5);
    assert_eq!(rig.reading(), (4, 1, 5));
}

#[test]
fn a_meter_cleared_on_a_running_clock_leaves_it_counting_beats_alone() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(5.5);
    rig.set("beats_per_bar", 0.0);
    rig.run_to(8.5);
    assert_eq!(rig.reading(), (0, 0, 0));
    assert_eq!(rig.summary().bar, None);
    assert!((rig.position() - 8.5).abs() < 0.05, "{}", rig.position());
}

/// "A reset returns to bar 1, beat 1, and adopts any pending meter at once."
#[test]
fn a_reset_returns_to_the_first_bar_and_adopts_a_pending_meter() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(5.5);
    assert_eq!(rig.reading(), (2, 2, 4));
    rig.set("beats_per_bar", 3.0);
    rig.block();
    assert_eq!(rig.reading().2, 4, "the new meter waits for the bar line");
    rig.running
        .set_control("clock", "reset", ControlValue::Bool(true))
        .unwrap();
    for _ in 0..4 {
        rig.block();
    }
    assert_eq!(rig.reading(), (1, 1, 3));
    rig.run_to(3.5);
    assert_eq!(rig.reading(), (2, 1, 3), "bars of 3 from the reset");
}

#[test]
fn a_reset_without_a_pending_meter_starts_again_at_bar_one_beat_one() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(6.5);
    assert_eq!(rig.reading(), (2, 3, 4));
    rig.running
        .set_control("clock", "reset", ControlValue::Bool(true))
        .unwrap();
    for _ in 0..4 {
        rig.block();
    }
    assert_eq!(rig.reading(), (1, 1, 4));
    assert_eq!(rig.summary().bar, Some(1));
}
