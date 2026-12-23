//! Criterion 2: bounded, finite, normal output under random modulation.

use super::rig::*;
use super::*;

/// Drives a fresh voice for `secs` seconds, every control and input at
/// random; `fixed_model` keeps one model.
fn stress(seed: u64, secs: f64, fixed_model: Option<usize>) {
    let mut v = voice(json!({}));
    let mut kept = vec![];
    if let Some(position) = fixed_model {
        v.select(position);
        kept.push("model");
    }
    let inputs = full_range(&mut v, Some(Input::Pulses));
    let stress = Stress {
        seed,
        frames: seconds(secs),
        kept: &kept,
        pinned: &[],
        inputs: &inputs,
    };
    stress.run(&mut v, format_args!("model {fixed_model:?}"));
}

/// Criterion: "Under full-range random modulation of every control and input
/// for 10 s, `audio` and `aux` stay within [-1, 1], with no NaN, infinities
/// or subnormals": every declared control over its range (model included, so
/// engines crossfade constantly), `frequency` 20 Hz to 20 kHz, `frequency_mod`
/// in [-1, 1], trigger edges and `level` in [0, 1]; per 1024-frame block,
/// per 32-frame block with per-sample inputs, and per sample; fixed seed.
/// Assumption: `frequency_mod` is meant to span [-1, 1].
#[test]
fn ten_seconds_of_random_modulation_stay_bounded() {
    stress(0xF0661E, 10.0, None);
}

/// Criterion: same bound with the model held on each engine in turn, so every
/// engine meets the full-range modulation rather than a crossfade of two.
#[test]
fn each_model_stays_bounded_under_random_modulation() {
    let count = voice(json!({})).models.len();
    for position in 0..count {
        stress(0xAB5 + position as u64, 4.0, Some(position));
    }
}

/// Criterion: same bound at the extremes of every control and input in
/// turn (all controls at min, then at max, with the frequency input at the
/// ends of the audible range and full-scale modulation).
#[test]
fn extremes_stay_bounded() {
    let count = voice(json!({})).models.len();
    for position in 0..count {
        for at_max in [false, true] {
            for hz in [20.0f32, 20_000.0] {
                let mut v = voice(json!({}));
                v.select(position);
                for meta in v.controls.clone() {
                    if let ControlKind::Number { min, max, .. } = meta.kind {
                        v.set(&meta.key, if at_max { max } else { min });
                    }
                }
                let (f, m, l) = (v.frequency_in, v.frequency_mod_in, v.level_in);
                v.hold(f, hz);
                v.hold(m, if at_max { 1.0 } else { -1.0 });
                v.hold(l, 1.0);
                let x = v.render(seconds(1.0));
                assert_bounded(&x, "audio", format_args!("model {position} at {hz} Hz"));
            }
        }
    }
}
