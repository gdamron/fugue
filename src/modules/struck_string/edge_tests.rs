//! The struck string at the edges of its rules: soft strikes after long
//! silence, bridge motion as the strings fall silent, a steady push on the
//! bridge, and pitches too high for the rate.

use super::tests::{gate, hold, play, strings, BLOCK, RATE};
use super::*;
use crate::factory::{apply_control_keys, GraphModule};
use crate::invention::declared::DeclaredSurface;
use crate::traits::rest::{Skip, Unbounded};

/// A struck string held directly, to run its loop cut by hand.
fn concrete(config: serde_json::Value) -> StruckString {
    let cells = Arc::new(ControlCells::new(TABLE.defaults()));
    let surface = DeclaredSurface::new(TABLE.clone(), cells.clone());
    apply_control_keys(&surface, &config, |key| TABLE.resolve(key).is_some()).unwrap();
    StruckString::with_cells(RATE, cells)
}

#[test]
fn a_soft_strike_sounds_the_same_after_a_long_silence() {
    let soft = serde_json::json!({ "velocity": 0.05, "hardness": 0.0 });
    let after = |idle: usize| {
        let mut module = strings(soft.clone());
        let (audio, _) = play(&mut *module, idle + 9_600, BLOCK, |m, n, len| {
            gate(m, n, len, idle, idle + 9_600)
        });
        audio[idle..].to_vec()
    };
    let first = after(0);
    assert!(first.iter().any(|x| x.abs() > 1.0e-4), "it sounds");
    assert_eq!(after(4 * RATE as usize), first);
}

#[test]
fn a_quickly_damped_loud_note_dies_away_without_a_step() {
    let mut module = strings(serde_json::json!({
        "frequency": 200.0, "stiffness": 0.0, "position": 0.5, "velocity": 1.0,
        "string_count": 1, "release": 0.01
    }));
    let (audio, _) = play(&mut *module, 3 * RATE as usize, BLOCK, |m, n, len| {
        gate(m, n, len, 0, 4_800)
    });
    let last = audio.iter().rposition(|x| *x != 0.0).unwrap();
    assert!(
        last < 3 * RATE as usize - BLOCK,
        "exactly silent within 3 s"
    );
    assert!(
        audio[last].abs() < 1.0e-6,
        "steps to silence from {}",
        audio[last]
    );
}

/// A damped note at `hz` with a bridge impulse at frame `at`, run in pieces of
/// `piece` frames, each played and then taken in.
fn impulse_near_silence(hz: f32, at: usize, piece: usize) -> Vec<f32> {
    let mut module = concrete(serde_json::json!({ "frequency": hz }));
    module.set_input_connected(BRIDGE_IN, true);
    module.set_input_connected(GATE_IN, true);
    let mut audio = Vec::new();
    let mut n = 0;
    while n < 96_000 {
        for i in 0..piece {
            module.inputs[GATE_IN][i] = if n + i < 4_800 { 1.0 } else { 0.0 };
            module.inputs[BRIDGE_IN][i] = if n + i == at { 0.5 } else { 0.0 };
        }
        module.emit(piece);
        audio.extend_from_slice(&module.audio[..piece]);
        module.absorb(piece);
        n += piece;
    }
    audio
}

#[test]
fn bridge_motion_as_the_strings_fall_silent_plays_the_same_in_any_pieces() {
    // High notes, whose short return lines put a reflection's slot near
    // the start of its line as often as not.
    for hz in [1_975.5, 2_093.0, 2_217.5, 2_349.3] {
        // Where the damped strings fall silent.
        let quiet = impulse_near_silence(hz, usize::MAX, 1);
        let silent_from = quiet.iter().rposition(|x| *x != 0.0).unwrap() + 1;
        for at in silent_from.saturating_sub(8)..silent_from + 4 {
            let whole = impulse_near_silence(hz, at, 3);
            assert_eq!(
                impulse_near_silence(hz, at, 1),
                whole,
                "{hz} Hz, impulse at {at}"
            );
            assert_eq!(
                impulse_near_silence(hz, at, 2),
                whole,
                "{hz} Hz, impulse at {at}"
            );
        }
    }
}

#[test]
fn bridge_motion_not_yet_heard_keeps_it_awake() {
    let mut module = strings(serde_json::json!({}));
    play(&mut *module, 96_000, BLOCK, |m, n, len| {
        gate(m, n, len, 0, 4_800)
    });
    assert!(matches!(module.skip(&Unbounded), Skip::Exact(_)));
    hold(&mut *module, BRIDGE_IN, 0.5);
    module.process(1);
    hold(&mut *module, BRIDGE_IN, 0.0);
    assert_eq!(module.skip(&Unbounded), Skip::Never);
}

/// Damped strings at 1 kHz knocked through the bridge at frames `at`, run
/// in pieces of `piece` frames.
fn knocked_at(at: &[usize], piece: usize) -> Vec<f32> {
    let mut module = concrete(serde_json::json!({
        "frequency": 1_000.0, "string_count": 1, "stiffness": 0.0, "release": 0.01
    }));
    module.set_input_connected(BRIDGE_IN, true);
    let mut audio = Vec::new();
    let mut n = 0;
    while n < 24_000 {
        for i in 0..piece {
            module.inputs[BRIDGE_IN][i] = if at.contains(&(n + i)) { 0.5 } else { 0.0 };
        }
        module.emit(piece);
        audio.extend_from_slice(&module.audio[..piece]);
        module.absorb(piece);
        n += piece;
    }
    audio
}

/// The frame at which damped strings knocked once at frame 480 are
/// silenced.
fn silent_after_one_knock() -> usize {
    let mut module = concrete(serde_json::json!({
        "frequency": 1_000.0, "string_count": 1, "stiffness": 0.0, "release": 0.01
    }));
    module.set_input_connected(BRIDGE_IN, true);
    let mut rang = false;
    (0..24_000)
        .find(|&n| {
            module.inputs[BRIDGE_IN][0] = if n == 480 { 0.5 } else { 0.0 };
            module.emit(1);
            rang |= !module.quiet.silenced;
            let silenced = rang && module.quiet.silenced;
            module.absorb(1);
            silenced
        })
        .unwrap()
}

#[test]
fn a_knock_just_after_the_strings_fall_silent_rings_like_the_first() {
    let peak = |x: &[f32]| x.iter().fold(0.0f32, |most, v| most.max(v.abs()));
    let silent_from = silent_after_one_knock();
    // A knock on the frame they fall silent goes with them; one on any
    // frame after rings.
    for after in 1..6 {
        let at = [480, silent_from + after];
        let whole = knocked_at(&at, 3);
        assert_eq!(knocked_at(&at, 1), whole, "{after} after");
        assert_eq!(knocked_at(&at, 2), whole, "{after} after");
        let (first, second) = (peak(&whole[480..2_880]), peak(&whole[at[1]..]));
        assert!(
            (second / first - 1.0).abs() < 0.1,
            "{after} after: {second} vs {first}"
        );
    }
}

#[test]
fn a_second_knock_after_silence_rings_like_the_first() {
    let whole = knocked_at(&[480, 12_480], 3);
    assert_eq!(knocked_at(&[480, 12_480], 1), whole);
    assert_eq!(knocked_at(&[480, 12_480], 2), whole);
    let peak = |x: &[f32]| x.iter().fold(0.0f32, |most, v| most.max(v.abs()));
    let (first, second) = (peak(&whole[480..2_880]), peak(&whole[12_480..14_880]));
    assert!(first > 1.0e-3, "it rings");
    assert!((second / first - 1.0).abs() < 0.1, "{second} after {first}");
}

#[test]
fn a_steady_push_on_the_bridge_leaves_no_offset() {
    let mut module = strings(serde_json::json!({
        "frequency": 1000.0, "string_count": 1, "stiffness": 0.0, "release": 10.0
    }));
    let (audio, _) = play(&mut *module, RATE as usize, BLOCK, |m, _, _| {
        hold(m, BRIDGE_IN, 0.01)
    });
    let mean = audio.iter().map(|&x| f64::from(x)).sum::<f64>() / audio.len() as f64;
    assert!(mean.abs() <= 1.0e-3, "mean {mean}");
}

#[test]
fn a_pitch_too_high_for_the_rate_plays_the_same_whatever_came_before() {
    let rate = 16_000;
    let after = |before: f32| {
        let built = StruckStringFactory
            .build(rate, &serde_json::json!({}))
            .unwrap();
        let GraphModule::Module(mut module) = built.module else {
            unreachable!()
        };
        let (audio, _) = play(&mut *module, 16_000, 64, |m, n, len| {
            hold(m, FREQUENCY_IN, if n < 4_096 { before } else { 4_000.0 });
            gate(m, n, len, 0, 3_000);
            for (i, x) in m.input_block_mut(GATE_IN)[..len].iter_mut().enumerate() {
                if n + i >= 4_096 {
                    *x = 1.0;
                }
            }
        });
        // Past the fade of what played before.
        audio[14_000..].to_vec()
    };
    let from_low = after(261.63);
    assert!(from_low.iter().any(|x| x.abs() > 1.0e-4), "it sounds");
    let peak = from_low.iter().fold(0.0f32, |most, x| most.max(x.abs()));
    let apart =
        (after(2_093.0).iter().zip(&from_low)).fold(0.0f32, |most, (a, b)| most.max((a - b).abs()));
    assert!(apart <= 1.0e-4 * peak, "{apart} apart, peak {peak}");
}
