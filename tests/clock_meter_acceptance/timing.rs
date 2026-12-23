//! Meter writes timed on a beat, and what lands on the next bar.

use super::*;

/// "A meter write can be timed like any other control write", and the timed
/// change is then adopted at the next bar line, not where it lands.
#[test]
fn a_timed_meter_write_lands_on_time_and_is_adopted_at_the_next_bar_line() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(4.5);
    let write = ControlWrite {
        intent: ControlWriteIntent::Perform,
        timing: ControlTiming {
            when: Some(ControlWhen::AfterBeats {
                beats: 1.0,
                clock: None,
            }),
            ttl_ms: None,
        },
        ..ControlWrite::new("clock", "beats_per_bar", ControlValue::Number(3.0))
    };
    let acks = rig.running.write_controls(&[write]);
    assert!(acks.error.is_none(), "{:?}", acks.error);
    rig.run_to(5.2);
    assert_eq!(rig.number("beats_per_bar"), 4.0, "not landed yet");
    rig.run_to(6.5);
    assert_eq!(rig.number("beats_per_bar"), 3.0, "landed at beat 5.5");
    assert_eq!(rig.reading(), (2, 3, 4), "bar 2 plays out on 4 beats");
    rig.run_to(8.5);
    assert_eq!(rig.reading(), (3, 1, 3));
    rig.run_to(11.5);
    assert_eq!(rig.reading(), (4, 1, 3));
}

/// A meter write timed on a bar line: it lands, and the clock ends up on it.
/// (Whether a write landing exactly on a bar line takes effect on that bar or
/// the next is left open by the spec, so only the settled meter is checked.)
#[test]
fn a_meter_write_timed_on_the_next_bar_ends_up_in_force() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(5.5);
    let write = ControlWrite {
        intent: ControlWriteIntent::Perform,
        timing: ControlTiming {
            when: Some(next_bar(Some(4.0))),
            ttl_ms: None,
        },
        ..ControlWrite::new("clock", "beats_per_bar", ControlValue::Number(3.0))
    };
    assert!(rig.running.write_controls(&[write]).error.is_none());
    rig.run_to(7.5);
    assert_eq!(rig.number("beats_per_bar"), 4.0);
    rig.run_to(8.5);
    assert_eq!(rig.number("beats_per_bar"), 3.0);
    rig.run_to(14.5);
    assert_eq!(rig.reading().2, 3);
}

/// "A 'next bar' request with no bar length lands on the clock's own next bar
/// line, including after a meter change."
#[test]
fn next_bar_without_a_length_lands_on_the_clocks_own_bar_line_after_a_meter_change() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(5.5);
    rig.set("beats_per_bar", 3.0);
    rig.run_to(8.5);
    assert_eq!(rig.reading(), (3, 1, 3));
    // Bar 3 runs from beat 8 to 11. A bar of 4 would end at 12.
    rig.timed_frequency(330.0, next_bar(None));
    rig.run_to(10.5);
    assert_eq!(rig.frequency(), 220.0, "not before the bar line");
    rig.run_to(11.5);
    assert_eq!(rig.frequency(), 330.0, "on the 3-beat bar's line, beat 11");
}

#[test]
fn next_bar_without_a_length_follows_a_metered_clock_from_the_start() {
    let rig = Rig::start(json!({ "beats_per_bar": 3 }));
    rig.run_to(1.5);
    rig.timed_frequency(330.0, next_bar(None));
    rig.run_to(2.5);
    assert_eq!(rig.frequency(), 220.0);
    rig.run_to(3.5);
    assert_eq!(rig.frequency(), 330.0, "the downbeat of bar 2 is beat 3");
}

/// "With no meter set, or with a bar length given, it behaves as it does
/// today": 4 beats with no meter, and multiples of a given length from beat 0
/// whatever the meter.
#[test]
fn next_bar_falls_back_to_four_beats_without_a_meter() {
    let rig = Rig::start(json!({}));
    rig.run_to(5.5);
    rig.timed_frequency(330.0, next_bar(None));
    rig.run_to(7.5);
    assert_eq!(rig.frequency(), 220.0);
    rig.run_to(8.5);
    assert_eq!(rig.frequency(), 330.0);
}

#[test]
fn next_bar_with_a_given_length_counts_multiples_from_beat_zero() {
    let rig = Rig::start(json!({ "beats_per_bar": 4 }));
    rig.run_to(4.5);
    rig.timed_frequency(330.0, next_bar(Some(3.0)));
    rig.run_to(5.5);
    assert_eq!(rig.frequency(), 220.0);
    rig.run_to(6.5);
    assert_eq!(rig.frequency(), 330.0, "beat 6 is the next multiple of 3");
}

#[test]
fn an_edit_timed_on_the_next_bar_lands_on_the_clocks_own_bar_line() {
    let rig = Rig::start(json!({ "beats_per_bar": 3 }));
    rig.run_to(4.5);
    let when = EditWhen::NextBar {
        beats_per_bar: None,
        clock: None,
    };
    let config = json!({ "frequency": 330.0 });
    let edit = (rig.running)
        .swap_module_at("osc", "oscillator", &config, true, &when, None)
        .unwrap();
    rig.run_to(6.5);
    let landed = rig.running.request_status(&edit.id).unwrap().landing.sample;
    // Bar 3 begins on beat 6, give or take the sample its edge rounds to.
    let bar_three = 6 * 200 * BLOCK as u64;
    assert!(landed.unwrap().abs_diff(bar_three) <= 1, "{landed:?}");
    assert_eq!(rig.frequency(), 330.0);
}

/// The wire shape: the bar length may be left out of the JSON.
#[test]
fn next_bar_may_leave_its_length_out_of_the_json() {
    let control: ControlWhen = serde_json::from_value(json!({ "kind": "next_bar" })).unwrap();
    assert_eq!(control, next_bar(None));
    let given: ControlWhen =
        serde_json::from_value(json!({ "kind": "next_bar", "beats_per_bar": 3 })).unwrap();
    assert_eq!(given, next_bar(Some(3.0)));
    let edit: EditWhen = serde_json::from_value(json!({ "kind": "next_bar" })).unwrap();
    assert_eq!(
        edit,
        EditWhen::NextBar {
            beats_per_bar: None,
            clock: None
        }
    );
    let edit: EditWhen =
        serde_json::from_value(json!({ "kind": "next_bar", "beats_per_bar": 6 })).unwrap();
    assert_eq!(
        edit,
        EditWhen::NextBar {
            beats_per_bar: Some(6.0),
            clock: None
        }
    );
}
