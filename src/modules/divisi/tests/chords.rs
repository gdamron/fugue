//! A divisi whose `note_off` is wired: each note ends by itself.

use super::*;
use crate::modules::note_off::{EARLIER_TOO, LATEST_ONLY};

/// One frame of the four inputs.
fn frame(divisi: &mut Divisi, frequency: f32, gate: f32, note_off: f32) {
    divisi.set_input("frequency", frequency).unwrap();
    divisi.set_input("velocity", 1.0).unwrap();
    divisi.set_input("gate", gate).unwrap();
    divisi.set_input("note_off", note_off).unwrap();
    divisi.process(1);
}

/// Strikes a note beside what is held, as a `note_player` does.
fn press(divisi: &mut Divisi, frequency: f32) {
    frame(divisi, frequency, 0.0, EARLIER_TOO);
    frame(divisi, frequency, 1.0, EARLIER_TOO);
}

/// The pitch of each voice that is held, by voice; 0 for the others.
fn held<const N: usize>(divisi: &Divisi) -> [f32; N] {
    std::array::from_fn(|v| {
        let port = |name: &str| divisi.get_output(&format!("{name}.{v}")).unwrap();
        port("frequency") * port("gate")
    })
}

#[test]
fn a_chord_is_held_and_each_note_ends_alone() {
    let mut divisi = Divisi::new(4);
    for pitch in [100.0, 200.0, 300.0] {
        press(&mut divisi, pitch);
    }
    assert_eq!(held(&divisi), [100.0, 200.0, 300.0, 0.0]);
    // An earlier one ends, the gate high.
    frame(&mut divisi, 300.0, 1.0, 200.0);
    assert_eq!(held(&divisi), [100.0, 0.0, 300.0, 0.0]);
    frame(&mut divisi, 300.0, 1.0, EARLIER_TOO);
    // The latest ends, and the gate falls with it.
    frame(&mut divisi, 300.0, 0.0, 300.0);
    assert_eq!(held(&divisi), [100.0, 0.0, 0.0, 0.0]);
    frame(&mut divisi, 300.0, 0.0, LATEST_ONLY);
    assert_eq!(held(&divisi), [0.0; 4]);
}

#[test]
fn a_new_note_takes_the_voice_that_has_rung_out_longest() {
    let mut divisi = Divisi::new(3);
    for pitch in [100.0, 200.0, 300.0] {
        press(&mut divisi, pitch);
    }
    frame(&mut divisi, 300.0, 1.0, 200.0);
    frame(&mut divisi, 300.0, 1.0, 100.0);
    // 200 ended first, though 100 was struck first. Nothing was struck
    // between, so the one struck first goes.
    press(&mut divisi, 400.0);
    assert_eq!(held(&divisi), [400.0, 0.0, 300.0]);
    frame(&mut divisi, 400.0, 1.0, 300.0);
    // 200's voice has been free since before 400 was struck.
    press(&mut divisi, 500.0);
    assert_eq!(held(&divisi), [400.0, 500.0, 0.0]);
}

#[test]
fn with_every_voice_held_the_oldest_gives_way_and_strikes_again() {
    let mut divisi = Divisi::new(2);
    press(&mut divisi, 100.0);
    press(&mut divisi, 200.0);
    frame(&mut divisi, 300.0, 0.0, EARLIER_TOO);
    frame(&mut divisi, 300.0, 1.0, EARLIER_TOO);
    // Low for a sample, so that its envelope strikes.
    assert_eq!(held(&divisi), [0.0, 200.0]);
    frame(&mut divisi, 300.0, 1.0, EARLIER_TOO);
    assert_eq!(held(&divisi), [300.0, 200.0]);
    // The key of the note that gave way changes nothing.
    frame(&mut divisi, 300.0, 1.0, 100.0);
    assert_eq!(held(&divisi), [300.0, 200.0]);
}

#[test]
fn a_repeated_pitch_returns_to_its_own_voice_when_asked() {
    let mut divisi = Divisi::new(3);
    divisi.reuse_pitch = true;
    for pitch in [100.0, 200.0] {
        press(&mut divisi, pitch);
    }
    frame(&mut divisi, 200.0, 1.0, 100.0);
    press(&mut divisi, 100.0);
    assert_eq!(held(&divisi), [100.0, 200.0, 0.0]);
    // Ending on the sample it is struck again, it still dips.
    frame(&mut divisi, 100.0, 0.0, EARLIER_TOO);
    frame(&mut divisi, 100.0, 1.0, 100.0);
    assert_eq!(held(&divisi), [0.0, 200.0, 0.0]);
    frame(&mut divisi, 100.0, 1.0, EARLIER_TOO);
    assert_eq!(held(&divisi), [100.0, 200.0, 0.0]);
}

#[test]
fn a_wire_that_goes_away_leaves_the_gate_to_hold_the_latest() {
    for (gate, left) in [(1.0, [0.0, 0.0, 300.0]), (0.0, [0.0; 3])] {
        let mut divisi = Divisi::new(3);
        for pitch in [100.0, 200.0, 300.0] {
            press(&mut divisi, pitch);
        }
        frame(&mut divisi, 300.0, gate, 0.0);
        assert_eq!(held(&divisi), left);
        // From here on, the gate's fall ends the latest.
        frame(&mut divisi, 300.0, 0.0, 0.0);
        assert_eq!(held(&divisi), [0.0; 3]);
        frame(&mut divisi, 400.0, 1.0, 0.0);
        assert_eq!(held(&divisi), [400.0, 0.0, 0.0]);
    }
}

#[test]
fn a_block_plays_as_its_frames_do() {
    // One end, one start and one that gives way, inside one block.
    let script: Vec<[f32; 3]> = [
        [100.0, 1.0, LATEST_ONLY],
        [100.0, 0.0, EARLIER_TOO],
        [200.0, 1.0, EARLIER_TOO],
        [200.0, 1.0, 100.0],
        [200.0, 0.0, EARLIER_TOO],
        [300.0, 1.0, EARLIER_TOO],
        [300.0, 0.0, 200.0],
        [400.0, 1.0, EARLIER_TOO],
        [400.0, 1.0, EARLIER_TOO],
        [400.0, 0.0, 400.0],
        [400.0, 0.0, LATEST_ONLY],
        [400.0, 0.0, LATEST_ONLY],
    ]
    .into_iter()
    .collect();
    let (mut whole, mut single) = (Divisi::new(2), Divisi::new(2));
    for port in ["frequency", "gate", "velocity", "note_off"] {
        whole.set_input(port, 1.0).unwrap();
    }
    for (i, &[frequency, gate, note_off]) in script.iter().enumerate() {
        whole.input_block_mut(FREQUENCY_IN)[i] = frequency;
        whole.input_block_mut(GATE_IN)[i] = gate;
        whole.input_block_mut(NOTE_OFF_IN)[i] = note_off;
    }
    whole.process(script.len());
    for (i, &[frequency, gate, note_off]) in script.iter().enumerate() {
        frame(&mut single, frequency, gate, note_off);
        for port in 0..single.outputs().len() {
            let (block, alone) = (whole.output_block(port)[i], single.output_block(port)[0]);
            assert_eq!(block, alone, "output {port}, frame {i}");
        }
    }
}
