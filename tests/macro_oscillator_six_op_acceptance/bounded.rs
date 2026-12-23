//! C3: bounded, finite output under random modulation, with and without
//! triggers.

use super::rig::*;
use super::*;

/// Unpatched (the voice drones), at random times, faster than 100 Hz, and
/// held.
const TRIGGERS: [Option<Input>; 4] = [
    None,
    Some(Input::Pulses),
    Some(Input::Train),
    Some(Input::High),
];

/// Drives a fresh `six_op_fm` voice for `secs` seconds: every control over its
/// range, or over the one `pinned` gives it, every input at random, and
/// `trigger` as given.
fn stress(seed: u64, secs: f64, trigger: Option<Input>, pinned: &[(&str, f32, f32)]) {
    let mut v = voice(json!({}));
    v.select(six_op());
    let inputs = full_range(&mut v, trigger);
    let stress = Stress {
        seed,
        frames: seconds(secs),
        kept: &["model"],
        pinned,
        inputs: &inputs,
    };
    let context = format!("trigger {trigger:?}, pinned {pinned:?}");
    stress.run(&mut v, context);
}

/// Criterion C3: "`audio` and `aux` stay finite and within +-1 under random
/// macro and pitch modulation, with and without triggers (including triggers
/// faster than 100 Hz and held gates)": every control (the three macros
/// included, so every patch is visited) over its range, in each of the four
/// trigger modes, per 1024-frame block, per 32-frame block with per-sample
/// inputs, and per sample.
#[test]
fn six_op_fm_stays_bounded_under_random_modulation() {
    for (i, trigger) in TRIGGERS.iter().enumerate() {
        stress(0x51A0 + i as u64, 3.0, *trigger, &[]);
    }
}

/// Criterion C3: the same bound with `harmonics` held on each patch in turn,
/// so every patch meets the modulation, in each trigger mode.
#[test]
fn every_patch_stays_bounded_under_random_modulation() {
    for patch in 0..32 {
        let h = patch_harmonics(patch);
        for (i, trigger) in TRIGGERS.iter().enumerate() {
            stress(
                0xAC0 + (patch * 4 + i) as u64,
                0.2,
                *trigger,
                &[("harmonics", h, h)],
            );
        }
    }
}
