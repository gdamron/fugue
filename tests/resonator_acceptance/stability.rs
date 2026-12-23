//! Criterion 5: bounded, finite, normal output under random modulation.

use super::rig::*;
use super::*;

/// Drives a fresh resonator for `secs` seconds, every control and input at
/// random; `fixed_model` keeps one model. `audio_gain` is the amplitude of
/// the white noise on `audio` (0 leaves `audio` unconnected, so the internal
/// exciter strikes on `strum`).
fn stress(seed: u64, secs: f64, fixed_model: Option<usize>, audio_gain: f32) {
    let mut r = reso(json!({}));
    let mut kept = vec![];
    if let Some(position) = fixed_model {
        r.select(position);
        kept.push("model");
    }
    let mut inputs = vec![(r.frequency_in, Input::Audible)];
    r.connect(r.frequency_in);
    if audio_gain > 0.0 {
        r.connect_audio();
        inputs.push((r.audio_in, Input::Between(-audio_gain, audio_gain)));
    }
    inputs.push((r.strum_in, Input::Pulses));
    let stress = Stress {
        seed,
        frames: seconds(secs),
        kept: &kept,
        pinned: &[],
        inputs: &inputs,
    };
    stress.run(
        &mut r,
        format_args!("model {fixed_model:?}, noise at {audio_gain}"),
    );
}

/// Criterion: "Under random full-range modulation of every control and the
/// inputs for a few seconds, output stays in [-1, 1], finite, no
/// subnormals": every declared control over its range (`model` and
/// `polyphony` included, so models and voice counts change constantly),
/// `frequency` input 20 Hz to 20 kHz, strum pulses of random length; per
/// 1024-frame block, per 32-frame block with per-sample inputs, and per
/// sample; fixed seed; 6 s; internal exciter.
#[test]
fn random_modulation_with_the_internal_exciter_stays_bounded() {
    stress(0x5E50, 6.0, None, 0.0);
}

/// Criterion: the same with white noise at full scale ([-1, 1]) on `audio`,
/// which switches the internal exciter off.
#[test]
fn random_modulation_with_noise_on_audio_stays_bounded() {
    stress(0xA0D10, 6.0, None, 1.0);
}

/// Criterion: the same with the model held on each in turn, so every model
/// meets the full-range modulation rather than a crossfade of two.
#[test]
fn each_model_stays_bounded_under_random_modulation() {
    let count = reso(json!({})).models.len();
    for position in 0..count {
        stress(0xAB5 + position as u64, 3.0, Some(position), 0.0);
        stress(0xCD7 + position as u64, 3.0, Some(position), 1.0);
    }
}

/// Criterion: the output bound holds for a hot excitation too.
/// Assumption: INTERFACE.md's "Output stays within [-1, 1]" is unconditional,
/// so noise at 8x full scale on `audio` is still bounded.
#[test]
fn hot_excitation_stays_bounded() {
    stress(0x407, 4.0, None, 8.0);
}

/// Criterion: the same bound with all numeric controls at their minimum,
/// then at their maximum (polyphony 1, then 4), `frequency` input at each
/// end of the audible range, and a strike every 100 ms, for each model.
#[test]
fn extremes_stay_bounded() {
    let count = reso(json!({})).models.len();
    for position in 0..count {
        for at_max in [false, true] {
            for hz in [20.0f32, 20_000.0] {
                let mut r = reso(json!({}));
                r.select(position);
                for meta in r.controls.clone() {
                    if let ControlKind::Number { min, max, .. } = meta.kind {
                        r.set(&meta.key, if at_max { max } else { min });
                    }
                }
                r.hold_frequency(hz);
                for _ in 0..15 {
                    r.strike();
                    r.run(seconds(0.1), BLOCK, |r, n| {
                        for (name, x) in r.outputs(n) {
                            assert_bounded(x, name, format_args!("model {position} at {hz} Hz"));
                        }
                    });
                }
            }
        }
    }
}
