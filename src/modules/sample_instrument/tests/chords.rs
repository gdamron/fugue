//! An instrument whose `note_off` is wired: each note ends by itself.

use serde_json::json;

use super::{build_instrument, freq, one_zone, run, TOL};
use crate::modules::note_off::{EARLIER_TOO, LATEST_ONLY};
use crate::test_support::wav::write_level_wav;

type Instrument = Box<dyn crate::Module + Send>;

/// Frames past a release or a stolen note's fade.
const FADED: usize = 1000;

/// An instrument on which C4, D4, E4 and F4 each add a level of their own
/// for as long as they are held: 0.01, 0.02, 0.04 and 0.08.
fn levels(voices: usize) -> Instrument {
    let keys = [(60, 0.01), (62, 0.02), (64, 0.04), (65, 0.08)];
    let recordings = keys.map(|(_, level)| write_level_wav(level, 88_200));
    let mut config = json!({ "zones": [], "voice_count": voices, "release": 0.01 });
    config["zones"] = (keys.iter().zip(&recordings))
        .map(|((note, _), path)| {
            let mut zone = one_zone(path)["zones"][0].take();
            zone["root_note"] = json!(note);
            zone["key_range"] = json!([note, note]);
            zone
        })
        .collect();
    build_instrument(config).0
}

fn frame(instrument: &mut Instrument, note: u8, gate: f32, note_off: f32) {
    instrument.set_input("frequency", freq(note)).unwrap();
    instrument.set_input("gate", gate).unwrap();
    instrument.set_input("note_off", note_off).unwrap();
    instrument.process(1);
}

/// Strikes `note` beside what is held, as a `note_player` does.
fn press(instrument: &mut Instrument, note: u8) {
    frame(instrument, note, 0.0, EARLIER_TOO);
    frame(instrument, note, 1.0, EARLIER_TOO);
}

/// What sounds once anything let go has faded, in hundredths.
#[track_caller]
fn assert_sounds(instrument: &mut Instrument, hundredths: f32) {
    run(instrument, FADED);
    let heard = instrument.get_output("audio_left").unwrap();
    assert!(
        (heard - hundredths / 100.0).abs() < TOL,
        "{heard} sounds, not {hundredths} hundredths"
    );
}

#[test]
fn a_chord_is_held_and_each_note_ends_alone() {
    let mut instrument = levels(8);
    for note in [60, 62, 64] {
        press(&mut instrument, note);
    }
    assert_sounds(&mut instrument, 7.0);
    // The latest key comes up first, and the gate with it.
    frame(&mut instrument, 64, 0.0, freq(64));
    frame(&mut instrument, 64, 0.0, EARLIER_TOO);
    assert_sounds(&mut instrument, 3.0);
    press(&mut instrument, 65);
    assert_sounds(&mut instrument, 11.0);
    frame(&mut instrument, 65, 1.0, freq(60));
    frame(&mut instrument, 65, 1.0, EARLIER_TOO);
    assert_sounds(&mut instrument, 10.0);
    // Only the latest is held from here on, by the gate alone.
    frame(&mut instrument, 65, 1.0, LATEST_ONLY);
    assert_sounds(&mut instrument, 8.0);
    frame(&mut instrument, 65, 0.0, LATEST_ONLY);
    assert_sounds(&mut instrument, 0.0);
}

#[test]
fn one_more_than_its_voices_takes_the_oldest_and_its_key_changes_nothing() {
    let mut instrument = levels(3);
    for note in [60, 62, 64, 65] {
        press(&mut instrument, note);
    }
    assert_sounds(&mut instrument, 14.0);
    frame(&mut instrument, 65, 1.0, freq(60));
    frame(&mut instrument, 65, 1.0, EARLIER_TOO);
    assert_sounds(&mut instrument, 14.0);
}

#[test]
fn the_pedal_holds_each_note_of_a_chord() {
    let mut instrument = levels(8);
    for note in [60, 62, 64] {
        press(&mut instrument, note);
    }
    instrument.set_input("pedal", 1.0).unwrap();
    frame(&mut instrument, 64, 1.0, freq(60));
    // The other two let go as nothing earlier is held and the gate is low.
    frame(&mut instrument, 64, 0.0, LATEST_ONLY);
    assert_sounds(&mut instrument, 7.0);
    instrument.set_input("pedal", 0.0).unwrap();
    assert_sounds(&mut instrument, 0.0);
}

#[test]
fn a_wire_that_goes_away_leaves_the_gate_to_hold_the_latest() {
    let mut instrument = levels(8);
    for note in [60, 62, 64] {
        press(&mut instrument, note);
    }
    frame(&mut instrument, 64, 1.0, 0.0);
    assert_sounds(&mut instrument, 4.0);
    frame(&mut instrument, 64, 0.0, 0.0);
    assert_sounds(&mut instrument, 0.0);
}

#[test]
fn a_note_a_control_struck_is_not_the_gates_to_end() {
    use super::super::controls::{index_of, InstrumentControl::NoteOn};
    use crate::control_request::RtValue;
    let mut instrument = levels(8);
    let control = index_of(NoteOn, 4);
    instrument.apply(control, RtValue::F32(65.0)).unwrap();
    press(&mut instrument, 60);
    press(&mut instrument, 62);
    assert_sounds(&mut instrument, 11.0);
    frame(&mut instrument, 62, 0.0, LATEST_ONLY);
    assert_sounds(&mut instrument, 8.0);
    frame(&mut instrument, 62, 0.0, freq(65));
    assert_sounds(&mut instrument, 0.0);
}
