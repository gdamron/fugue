//! Bounded, finite output under random controls and random triggers.

use super::rig::*;
use super::*;

/// Drives a fresh voice on `name` for `secs` seconds, every control and input
/// at random.
fn stress(name: &str, seed: u64, secs: f64) {
    let mut v = engine(name);
    let inputs = full_range(&mut v, Some(Input::Pulses));
    let stress = Stress {
        seed,
        frames: seconds(secs),
        kept: &["model"],
        pinned: &[],
        inputs: &inputs,
    };
    stress.run(&mut v, name);
}

/// Criterion: "audio and aux within +-1, finite" under "random control writes
/// and random triggers for a few seconds": every declared control (except
/// `model`) over its whole range on each call, `frequency` 20 Hz to 20 kHz,
/// `frequency_mod` in [-1, 1], `level` in [0, 1] and random-length trigger
/// pulses; per 1024-frame block, per 32-frame block with per-sample inputs,
/// and per sample; 3 s per engine, fixed seed.
mod random_modulation_stays_bounded {
    use super::*;

    fn run(name: &str) {
        let position = NEW.iter().position(|n| *n == name).unwrap();
        stress(name, 0xE16 + position as u64, 3.0);
    }

    each_new_model!(run);
}

/// Criterion: same bound at the extremes of every control and input in turn
/// (all controls at min, then at max, at the ends of the audible range, with
/// full-scale modulation and a trigger train every 0.25 s).
mod extremes_stay_bounded {
    use super::*;

    fn run(name: &str) {
        for at_max in [false, true] {
            for hz in [20.0f32, 20_000.0] {
                let mut v = engine(name);
                for meta in v.controls.clone() {
                    if meta.key == "model" {
                        continue;
                    }
                    if let ControlKind::Number { min, max, .. } = meta.kind {
                        v.set(&meta.key, if at_max { max } else { min });
                    }
                }
                let (f, m, l) = (v.frequency_in, v.frequency_mod_in, v.level_in);
                v.hold(f, hz);
                v.hold(m, if at_max { 1.0 } else { -1.0 });
                v.hold(l, 1.0);
                let train: Vec<usize> = (0..4).map(|k| T0 + k * seconds(0.25)).collect();
                let (audio, aux) = v.render_driven(seconds(1.0), pulses(&train));
                assert_bounded(&audio, "audio", name);
                assert_bounded(&aux, "aux", name);
            }
        }
    }

    each_new_model!(run);
}
