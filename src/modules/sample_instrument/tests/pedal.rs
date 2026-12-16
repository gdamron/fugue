//! The damper pedal: a key that comes up while the pedal is down keeps its
//! note, and the pedal coming up releases the notes whose keys are up.

use super::{build_instrument, freq, run, write_level_wav, write_levels_wav, TOL};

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
    let (mut instrument, path) = constant(0.25);
    pedal(&mut instrument, true);
    strike(&mut instrument, 60, 100);
    lift(&mut instrument, 100);
    strike(&mut instrument, 64, 100);
    lift(&mut instrument, 100);
    // C4 again: its own voice retriggers, E4 keeps ringing.
    strike(&mut instrument, 60, RELEASED);
    assert!(
        (heard(&instrument) - 0.5).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    lift(&mut instrument, RELEASED);
    assert!(
        (heard(&instrument) - 0.5).abs() < TOL,
        "{}",
        heard(&instrument)
    );
    pedal(&mut instrument, false);
    run(&mut instrument, RELEASED);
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
fn the_pedal_release_steps_no_more_than_the_note_does_while_it_sounds() {
    // A 220.5 Hz sine at its root, so the note's own steps are known.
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
    let mut last = 0.0;
    let mut largest = 0.0_f32;
    let mut step = |instrument: &mut Instrument, frames: usize, largest: &mut f32| {
        for _ in 0..frames {
            instrument.process(1);
            let now = heard(instrument);
            *largest = largest.max((now - last).abs());
            last = now;
        }
    };
    step(&mut instrument, 500, &mut largest);
    instrument.set_input("gate", 0.0).unwrap();
    step(&mut instrument, 1_000, &mut largest);
    let sounding = largest;
    let mut releasing = 0.0;
    pedal(&mut instrument, false);
    step(&mut instrument, 4_000, &mut releasing);
    assert!(releasing <= sounding + 1e-6, "{releasing} > {sounding}");
    assert!(last.abs() < TOL, "the note has faded: {last}");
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
        let (mut instrument, path) = constant(0.25);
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
        instrument.set_control("note_on", 62.0).unwrap();
        keep(&mut instrument, 50);
        instrument.set_control("note_off", 62.0).unwrap();
        keep(&mut instrument, RELEASED);
        let _ = std::fs::remove_file(path);
        heard_all
    };
    assert_eq!(play(false), play(true));
}
