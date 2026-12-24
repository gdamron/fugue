//! The damper pedal: a key that comes up while the pedal is down keeps its
//! note, and the pedal coming up releases the notes whose keys are up.

use super::{build_instrument, freq, run, TOL};
use crate::test_support::wav::{write_level_wav, write_levels_wav};

type Instrument = Box<dyn crate::Module + Send>;

/// Strikes `note` on the gate line and holds the key down for `frames`.
fn strike(instrument: &mut Instrument, note: u8, frames: usize) {
    instrument.set_input("frequency", freq(note)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    run(instrument, frames);
}

/// Lets the gate line's key up for `frames`.
fn lift(instrument: &mut Instrument, frames: usize) {
    instrument.set_input("gate", 0.0).unwrap();
    run(instrument, frames);
}

fn pedal(instrument: &mut Instrument, down: bool) {
    instrument
        .set_input("pedal", if down { 1.0 } else { 0.0 })
        .unwrap();
}

fn heard(instrument: &Instrument) -> f32 {
    instrument.get_output("audio_left").unwrap()
}

/// One zone over every key whose sample holds `level` for a second, so
/// each sounding note adds `level`, released over 10 ms.
fn constant(level: f32) -> (Instrument, std::path::PathBuf) {
    let path = write_level_wav(level, 44_100);
    let (instrument, _surface) = build_instrument(serde_json::json!({
        "release": 0.01,
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    }));
    (instrument, path)
}

/// Frames past a 10 ms release.
const RELEASED: usize = 600;

#[test]
fn two_keys_struck_under_the_pedal_both_ring() {
    let (mut instrument, path) = constant(0.25);
    pedal(&mut instrument, true);
    strike(&mut instrument, 60, 100);
    lift(&mut instrument, 100);
    strike(&mut instrument, 64, 100);
    lift(&mut instrument, RELEASED);
    assert!(
        (heard(&instrument) - 0.5).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn the_pedal_coming_up_releases_the_keys_that_are_up_and_not_one_still_down() {
    let (mut instrument, path) = constant(0.25);
    pedal(&mut instrument, true);
    strike(&mut instrument, 60, 100);
    lift(&mut instrument, 100);
    strike(&mut instrument, 64, 100);
    lift(&mut instrument, 100);
    // The third key is still down as the pedal comes up.
    strike(&mut instrument, 67, 100);
    assert!((heard(&instrument) - 0.75).abs() < TOL);
    pedal(&mut instrument, false);
    run(&mut instrument, RELEASED);
    assert!(
        (heard(&instrument) - 0.25).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    // It releases as its own key comes up.
    lift(&mut instrument, RELEASED);
    assert!(heard(&instrument).abs() < TOL, "{}", heard(&instrument));
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_pedal_pressed_after_a_key_came_up_does_not_catch_its_note() {
    let (mut instrument, path) = constant(0.25);
    pedal(&mut instrument, false);
    strike(&mut instrument, 60, 100);
    lift(&mut instrument, 10);
    pedal(&mut instrument, true);
    run(&mut instrument, RELEASED);
    assert!(heard(&instrument).abs() < TOL, "{}", heard(&instrument));
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_key_struck_again_under_the_pedal_sounds_again_beside_the_others() {
    // Each note strikes at 0.4 and settles to 0.2 after 400 frames, so a
    // re-strike shows as its own attack.
    let mut levels = vec![0.4; 400];
    levels.resize(44_100, 0.2);
    let path = write_levels_wav(&levels);
    let (mut instrument, _surface) = build_instrument(serde_json::json!({
        "release": 0.01,
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    }));
    pedal(&mut instrument, true);
    strike(&mut instrument, 60, 100);
    lift(&mut instrument, 100);
    strike(&mut instrument, 64, 100);
    lift(&mut instrument, 400);
    assert!(
        (heard(&instrument) - 0.4).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    // C4 again: its own voice strikes anew, E4 keeps ringing.
    strike(&mut instrument, 60, 200);
    assert!(
        (heard(&instrument) - 0.6).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    // Its key is down again: the pedal coming up lets E4 go, not C4.
    pedal(&mut instrument, false);
    run(&mut instrument, RELEASED);
    assert!(
        (heard(&instrument) - 0.2).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    lift(&mut instrument, RELEASED);
    assert!(heard(&instrument).abs() < TOL, "{}", heard(&instrument));
    let _ = std::fs::remove_file(path);
}

#[test]
fn the_note_off_control_is_a_key_coming_up_so_the_pedal_holds_it() {
    let (mut instrument, path) = constant(0.25);
    pedal(&mut instrument, true);
    run(&mut instrument, 1);
    instrument.set_control("note_on", 60.0).unwrap();
    run(&mut instrument, 100);
    instrument.set_control("note_off", 60.0).unwrap();
    run(&mut instrument, RELEASED);
    assert!(
        (heard(&instrument) - 0.25).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    pedal(&mut instrument, false);
    run(&mut instrument, RELEASED);
    assert!(heard(&instrument).abs() < TOL, "{}", heard(&instrument));
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_note_off_control_takes_the_pedal_as_the_last_sample_heard_it() {
    // (pedal before, pedal on the note off's sample, held)
    for (before, on, held) in [
        (true, true, true),
        (false, false, false),
        (true, false, true),
        (false, true, false),
    ] {
        let (mut instrument, path) = constant(0.25);
        pedal(&mut instrument, before);
        instrument.set_control("note_on", 60.0).unwrap();
        run(&mut instrument, 100);
        // A note off lands before its block's inputs are read: the pedal
        // moving on its very sample comes after it.
        instrument.set_control("note_off", 60.0).unwrap();
        pedal(&mut instrument, on);
        run(&mut instrument, RELEASED);
        let want = if held && on { 0.25 } else { 0.0 };
        assert!(
            (heard(&instrument) - want).abs() < TOL,
            "pedal {before} then {on}: heard {}",
            heard(&instrument)
        );
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn the_pedal_release_fades_without_a_step_larger_than_the_note_makes() {
    // A sine of 200 frames per cycle at its root.
    let sine: Vec<f32> = (0..44_100)
        .map(|n| 0.5 * (std::f32::consts::TAU * n as f32 / 200.0).sin())
        .collect();
    let path = write_levels_wav(&sine);
    let (mut instrument, _surface) = build_instrument(serde_json::json!({
        "release": 0.05,
        "zones": [ { "root_note": 57, "asset": path.to_str().unwrap() } ]
    }));
    pedal(&mut instrument, true);
    instrument.set_input("frequency", freq(57)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    let mut out = Vec::new();
    let mut play = |instrument: &mut Instrument, frames: usize| {
        for _ in 0..frames {
            instrument.process(1);
            out.push(heard(instrument));
        }
    };
    play(&mut instrument, 500);
    instrument.set_input("gate", 0.0).unwrap();
    // The pedal lifts at a peak of the wave, where a cut would step most.
    play(&mut instrument, 1_050);
    pedal(&mut instrument, false);
    play(&mut instrument, 4_000);
    let largest = |from: usize, to: usize| {
        out[from..to]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max)
    };
    let peak = |from: usize, to: usize| out[from..to].iter().fold(0.0_f32, |m, x| m.max(x.abs()));
    let lift = 1_550;
    assert!(
        out[lift].abs() > 0.45,
        "the lift is at a peak: {}",
        out[lift]
    );
    assert!(largest(lift - 1, out.len()) <= largest(0, lift) + 1e-6);
    // A 50 ms (2205-frame) fade: about half the note 1100 frames on, and
    // nothing once it has run.
    let midway = peak(lift + 1_000, lift + 1_200);
    assert!(midway > 0.2 && midway < 0.3, "{midway}");
    assert!(peak(lift + 2_300, out.len()) < TOL);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_full_pool_steals_a_note_the_pedal_holds_before_a_key_still_down() {
    let low = write_level_wav(0.1, 44_100);
    let mid = write_level_wav(0.2, 44_100);
    let high = write_level_wav(0.4, 44_100);
    let zone = |note: u8, path: &std::path::PathBuf| serde_json::json!({ "root_note": note, "asset": path.to_str().unwrap() });
    let (mut instrument, _surface) = build_instrument(serde_json::json!({
        "voice_count": 2,
        "release": 0.01,
        "zones": [zone(48, &low), zone(60, &mid), zone(64, &high)]
    }));
    pedal(&mut instrument, true);
    // The oldest note's key stays down (a held control note).
    instrument.set_control("note_on", 48.0).unwrap();
    run(&mut instrument, 10);
    strike(&mut instrument, 60, 100);
    lift(&mut instrument, 100);
    // The pool is full: the pedal-held note gives way, not the key down.
    instrument.set_control("note_on", 64.0).unwrap();
    run(&mut instrument, RELEASED);
    assert!(
        (heard(&instrument) - 0.5).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    for path in [low, mid, high] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn a_pedal_held_up_plays_exactly_as_an_unpatched_one() {
    let play = |patched: bool| {
        // Two voices, each note on its own level, so a different steal or
        // fade shows.
        let paths: Vec<_> = [0.1, 0.2, 0.3, 0.4]
            .iter()
            .map(|&level| write_level_wav(level, 44_100))
            .collect();
        let zones: Vec<_> = [48, 60, 64, 67]
            .iter()
            .zip(&paths)
            .map(|(note, path)| serde_json::json!({ "root_note": note, "asset": path.to_str().unwrap() }))
            .collect();
        let (mut instrument, _surface) = build_instrument(serde_json::json!({
            "voice_count": 2, "release": 0.01, "zones": zones
        }));
        if patched {
            pedal(&mut instrument, false);
        }
        let mut heard_all = Vec::new();
        let mut keep = |instrument: &mut Instrument, frames: usize| {
            for _ in 0..frames {
                instrument.process(1);
                heard_all.push(heard(instrument).to_bits());
            }
        };
        for note in [60, 64, 60, 67] {
            instrument.set_input("frequency", freq(note)).unwrap();
            instrument.set_input("gate", 1.0).unwrap();
            keep(&mut instrument, 50);
            instrument.set_input("gate", 0.0).unwrap();
            keep(&mut instrument, 30);
        }
        // An older held note let go and a new one struck in one batch,
        // with a younger note still releasing: the steal picks the same.
        instrument.set_control("note_on", 48.0).unwrap();
        keep(&mut instrument, 50);
        instrument.set_input("frequency", freq(64)).unwrap();
        instrument.set_input("gate", 1.0).unwrap();
        keep(&mut instrument, 50);
        instrument.set_input("gate", 0.0).unwrap();
        keep(&mut instrument, 5);
        instrument.set_control("note_off", 48.0).unwrap();
        instrument.set_control("note_on", 67.0).unwrap();
        keep(&mut instrument, 50);
        // A release written after a note off in one batch takes its fade.
        instrument.set_control("note_off", 67.0).unwrap();
        instrument.set_control("release", 1.0).unwrap();
        keep(&mut instrument, 2_000);
        for path in paths {
            let _ = std::fs::remove_file(path);
        }
        heard_all
    };
    assert_eq!(play(false), play(true));
}
