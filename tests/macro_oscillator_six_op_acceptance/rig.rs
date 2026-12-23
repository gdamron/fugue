//! Six-operator FM voices on a patch, and triggers for them.

use super::*;

#[path = "../support/macro_voice.rs"]
mod macro_voice;

pub use macro_voice::*;

pub fn six_op() -> usize {
    model_position("six_op_fm")
}

/// The 32 patch names in index order.
pub const PATCH_NAMES: [&str; 32] = [
    "glass piano",
    "soft tine keys",
    "bright tine keys",
    "reed keys",
    "funky pluck keys",
    "quill keys",
    "toy piano",
    "music box",
    "tubular bell",
    "glockenspiel",
    "vibraphone",
    "marimba",
    "kalimba",
    "steel pan",
    "gong",
    "crystal bell",
    "solid bass",
    "slap bass",
    "rubber bass",
    "sub pluck",
    "harp",
    "plucked silk",
    "nylon guitar",
    "twang",
    "drawbar organ",
    "reed organ",
    "warm pad",
    "glass pad",
    "brass section",
    "flute",
    "reed lead",
    "metal drone",
];

/// `harmonics` at the centre of patch `i`'s band.
pub fn patch_harmonics(i: usize) -> f32 {
    (i as f32 + 0.5) / 32.0
}

/// A `six_op_fm` voice on patch `patch` at 220 Hz with `controls` applied
/// after, trigger unpatched (droning), rendered 0.3 s past its start.
pub fn drone(patch: usize, controls: &[(&str, f32)]) -> Voice {
    let mut v = voice(json!({}));
    v.select(six_op());
    v.set_all(&[("frequency", 220.0), ("harmonics", patch_harmonics(patch))]);
    v.set_all(controls);
    v.render(seconds(0.3));
    v
}

/// A fresh `six_op_fm` voice on `patch` at 220 Hz with the trigger patched.
pub fn triggered(patch: usize, controls: &[(&str, f32)]) -> Voice {
    let mut v = voice(json!({}));
    v.select(six_op());
    v.set_all(&[("frequency", 220.0), ("harmonics", patch_harmonics(patch))]);
    v.set_all(controls);
    let port = v.trigger_in;
    v.connect(port);
    v
}

/// A trigger signal of `frames` frames, high over each `(from, to)` range.
pub fn gate(frames: usize, highs: &[(usize, usize)]) -> Vec<f32> {
    let mut g = vec![0.0; frames];
    for (from, to) in highs {
        g[*from..(*to).min(frames)].fill(1.0);
    }
    g
}

/// Renders `trigger.len()` frames in `HOST_BLOCK`-frame blocks with the
/// trigger patched and fed from `trigger`; `before_block(voice, frame)` runs
/// before each block (for control writes). Returns (audio, aux).
pub fn drive(
    v: &mut Voice,
    trigger: &[f32],
    mut before_block: impl FnMut(&mut Voice, usize),
) -> (Vec<f32>, Vec<f32>) {
    let port = v.trigger_in;
    v.connect(port);
    let (mut audio, mut aux) = (Vec::new(), Vec::new());
    let mut at = 0;
    while at < trigger.len() {
        let n = (trigger.len() - at).min(HOST_BLOCK);
        before_block(v, at);
        v.input_block(port)[..n].copy_from_slice(&trigger[at..at + n]);
        v.process(n);
        audio.extend_from_slice(v.audio(n));
        aux.extend_from_slice(v.aux(n));
        at += n;
    }
    (audio, aux)
}

/// `drive` without control writes, audio only.
pub fn play(v: &mut Voice, trigger: &[f32]) -> Vec<f32> {
    drive(v, trigger, |_, _| {}).0
}
