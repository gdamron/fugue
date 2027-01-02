//! A chord held on a development instance as its voice count changes alone:
//! the notes on the voices it drops sound on, each until `note_off` ends it,
//! as if nothing had changed, and with a clean audio thread.

use super::catalog_voices::{clean_block, pad_rig, VOICED};
use super::*;
use crate::modules::note_off::{EARLIER_TOO, LATEST_ONLY};
use crate::test_support::signal::rms;
use std::f32::consts::TAU;

/// The pad at `count` voices, quick to sound and to fall silent.
fn pad_at(count: usize) -> serde_json::Value {
    serde_json::json!({ "voice_count": count, "attack": 0.001, "release": 0.01 })
}

/// Writes the inputs a `note_player` drives and plays a clean block.
fn frame(rig: &mut Rig, frequency: f32, gate: f32, note_off: f32) {
    for (input, value) in [
        ("frequency", frequency),
        ("gate", gate),
        ("note_off", note_off),
    ] {
        rig.live.write_input("pad", input, value).unwrap();
    }
    clean_block(rig, &format!("{frequency} Hz, {gate}, {note_off}")).unwrap();
}

/// A rig holding a chord on the first four of eight voices.
fn holding() -> Rig {
    let mut rig = pad_rig();
    rig.render(1);
    let built = rig.build("pad", VOICED, pad_at(8));
    rig.live
        .edit(|change| {
            change.upsert("pad", built);
            change.connect(edge("pad", "audio", "dac", "audio"))
        })
        .unwrap();
    rig.render(2);
    for frequency in [220.0, 330.0, 440.0, 550.0] {
        frame(&mut rig, frequency, 0.0, EARLIER_TOO);
        frame(&mut rig, frequency, 1.0, EARLIER_TOO);
    }
    rig
}

fn resize(rig: &mut Rig, count: usize) {
    let built = rig.build("pad", VOICED, pad_at(count));
    let committed = rig
        .live
        .edit(|change| {
            change.upsert_carried("pad", built);
            Ok(())
        })
        .unwrap();
    assert_eq!(committed.carried, ["pad"]);
}

/// What the chord plays as its notes end one by one: 440, on a dropped
/// voice, then 330, on a kept one, then a new note, then all but that one,
/// then that one. The level after each, and all of it.
fn let_go(rig: &mut Rig) -> (Vec<f32>, Vec<f32>) {
    let (mut levels, mut all) = (Vec::new(), Vec::new());
    let mut hear = |rig: &mut Rig| {
        let out = rig.render(40);
        levels.push(rms(&out[out.len() / 2..]));
        all.extend(out);
    };
    hear(rig);
    for step in [
        (550.0, 1.0, 440.0),
        (550.0, 1.0, 330.0),
        (660.0, 0.0, EARLIER_TOO),
        (660.0, 1.0, LATEST_ONLY),
        (660.0, 0.0, LATEST_ONLY),
    ] {
        frame(rig, step.0, step.1, step.2);
        // A pitch is said for a sample; at an input held by hand, a block.
        if step.2 > 0.0 {
            frame(rig, step.0, step.1, EARLIER_TOO);
        }
        hear(rig);
    }
    (levels, all)
}

#[test]
fn a_chord_on_voices_that_go_sounds_on_until_each_note_ends() {
    let (levels, unshrunk) = let_go(&mut holding());
    let [chord, three, two, more, one, none] = levels[..] else {
        unreachable!("six stretches are heard")
    };
    assert!(chord > three && three > two, "each note let go: {levels:?}");
    assert!(more > 1e-3 && one > 1e-3, "one is held on: {levels:?}");
    assert!(none < one * 0.01, "none is left sounding: {levels:?}");
    // The voices kept are 0 and 1, then 0 alone, so 440 and 550 sound on
    // voices that left.
    for count in [2, 1] {
        let mut rig = holding();
        resize(&mut rig, count);
        let (_, shrunk) = let_go(&mut rig);
        // Up to the new note, which takes another voice, all is the same.
        let same = unshrunk.len() / 6 * 3;
        let apart = (unshrunk[..same].iter().zip(&shrunk[..same]))
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(apart < 1e-4, "{count} voices: {apart} apart");
        let end = rms(&shrunk[shrunk.len() * 11 / 12..]);
        assert!(end < one * 0.01, "{count} voices: {end} left sounding");
    }
}

#[test]
fn a_chord_sounds_on_as_voices_are_added() {
    let (_, eight) = let_go(&mut holding());
    let mut rig = holding();
    resize(&mut rig, 16);
    let (_, sixteen) = let_go(&mut rig);
    let apart = (eight.iter().zip(&sixteen))
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(apart < 1e-4, "{apart} apart");
}

/// A note still held outlasts those let go, however many of them ring out.
#[test]
fn a_held_note_on_a_voice_that_left_outlasts_the_notes_let_go() {
    let long = |count| serde_json::json!({ "voice_count": count, "attack": 0.001, "release": 4.0 });
    let resize = |rig: &mut Rig, count: usize| {
        let built = rig.build("pad", VOICED, long(count));
        rig.live
            .edit(|change| {
                change.upsert_carried("pad", built);
                Ok(())
            })
            .unwrap();
        rig.render(2);
    };
    let mut rig = pad_rig();
    rig.render(1);
    let built = rig.build("pad", VOICED, long(16));
    rig.live
        .edit(|change| {
            change.upsert("pad", built);
            change.connect(edge("pad", "audio", "dac", "audio"))
        })
        .unwrap();
    let strike = |rig: &mut Rig, frequency: f32, lets_go: bool| {
        frame(rig, frequency, 0.0, EARLIER_TOO);
        frame(rig, frequency, 1.0, EARLIER_TOO);
        if lets_go {
            frame(rig, frequency, 1.0, frequency);
        }
    };
    // How loud the held note is, among the others.
    let held = |rig: &mut Rig| {
        let heard = rig.render(150);
        let step = TAU * 440.0 / SAMPLE_RATE as f32;
        let turn = |of: fn(f32) -> f32| -> f32 {
            let turned = heard.iter().enumerate();
            turned.map(|(i, x)| x * of(step * i as f32)).sum()
        };
        turn(f32::sin).hypot(turn(f32::cos)) / heard.len() as f32
    };
    strike(&mut rig, 100.0, true);
    strike(&mut rig, 440.0, false);
    let alone = held(&mut rig);
    for _ in 0..2 {
        for _ in 0..14 {
            strike(&mut rig, 100.0, true);
        }
        resize(&mut rig, 1);
        resize(&mut rig, 16);
    }
    // Each leaves fourteen: more than may ring out at once.
    let after = held(&mut rig);
    assert!(alone > 0.01 && after > 0.8 * alone, "{alone}, then {after}");
}
