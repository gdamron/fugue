//! A3: bounded, finite output under random modulation and at extremes.

use super::rig::*;
use super::*;

/// Drives a fresh voice on `model` for `secs` seconds: every control over its
/// range, or over the one `pinned` gives it, and every input at random.
pub fn stress(seed: u64, secs: f64, model: usize, pinned: &[(&str, f32, f32)]) {
    let mut v = voice(json!({}));
    v.select(model);
    let inputs = full_range(&mut v, Some(Input::Pulses));
    let stress = Stress {
        seed,
        frames: seconds(secs),
        kept: &["model"],
        pinned,
        inputs: &inputs,
    };
    stress.run(&mut v, format_args!("model {model}"));
}

/// Criterion A3: "`audio` and `aux` stay finite and within +-1 under random
/// macro and pitch modulation": every control over its range (the three
/// macros included), `frequency` 20 Hz to 20 kHz, `frequency_mod` in [-1, 1],
/// trigger edges and `level` in [0, 1]; per 1024-frame block, per 32-frame
/// block with per-sample inputs, and per sample; fixed seeds.
#[test]
fn wavetable_stays_bounded_under_random_modulation() {
    let position = wavetable();
    for seed in [0x7AB1E, 0xBEEF] {
        stress(seed, 3.0, position, &[]);
    }
}

/// Criterion A3: "... and at extreme settings": every corner of the three
/// macros, with the frequency input at both ends of the audible range and
/// full-scale modulation in both directions.
#[test]
fn wavetable_stays_bounded_at_extreme_settings() {
    let position = wavetable();
    for corner in 0..8u32 {
        let macros = [
            ("harmonics", (corner & 1) as f32),
            ("timbre", ((corner >> 1) & 1) as f32),
            ("morph", ((corner >> 2) & 1) as f32),
        ];
        for hz in [20.0f32, 20_000.0] {
            for fm_value in [-1.0f32, 1.0] {
                let mut v = voice(json!({}));
                v.select(position);
                v.set_all(&macros);
                v.set("frequency_mod_depth", 1000.0);
                let (f, m, l) = (v.frequency_in, v.frequency_mod_in, v.level_in);
                v.hold(f, hz);
                v.hold(m, fm_value);
                v.hold(l, 1.0);
                let (audio, aux) = v.render_both(seconds(0.4));
                let context = format!("{macros:?}, {hz} Hz, fm {fm_value}");
                assert_bounded(&audio, "audio", &context);
                assert_bounded(&aux, "aux", &context);
            }
        }
    }
}
