//! Criterion "a live reload that adds a module to the loop, or changes the
//! delay's max_time, applies within one block with no click".
//!
//! A running invention is driven by hand, 64 frames at a time; the reload is
//! made between two blocks, so it must be heard in the very next one. The loop
//! is a sustained 220 Hz sine (level 0.3) through a delay of 48 samples
//! (chunks of 48 > 1 frame) and a vca at 0.5 outside the atom.
//!
//! "No click" here: the output never steps by more than 1.5 times the largest
//! step of the same invention rendered without the reload, except where the
//! spec itself removes signal (see the max_time test).

use super::*;

const PRE: usize = 40;
const POST: usize = 20;
/// A newly patched audio cable ramps in over 10 ms: 480 frames at 48 kHz.
const RAMP: usize = 480;

fn sine_loop(max_time: Option<f64>, dry_on_right: bool) -> Doc {
    let mut cfg = json!({ "time": 0.001, "min_time": 0.001, "feedback": 0.0 });
    if let Some(max) = max_time {
        cfg["max_time"] = json!(max);
    }
    let doc = Doc::new()
        .add(
            "osc",
            "oscillator",
            json!({ "waveform": "sine", "frequency": 220.0 }),
        )
        .add("src", "vca", json!({ "level": 0.3 }))
        .add("d", "delay", cfg)
        .add("loop", "vca", json!({ "level": 0.5 }))
        .add("dac", "dac", json!({ "soft_clip": false }))
        .wire("osc", "audio", "src", "audio")
        .wire("src", "audio", "d", "audio")
        .wire("d", "audio", "loop", "audio")
        .wire("loop", "audio", "d", "audio")
        .wire("d", "audio", "dac", "audio_left");
    if dry_on_right {
        doc.wire("src", "audio", "dac", "audio_right")
    } else {
        doc
    }
}

/// The loop with a unity-gain `probe` vca added between the delay and the
/// loop vca, and tapped to the right output.
fn with_probe(doc: Doc) -> Doc {
    doc.add("probe", "vca", json!({ "level": 1.0 }))
        .unwire("d", "audio", "loop", "audio")
        .wire("d", "audio", "probe", "audio")
        .wire("probe", "audio", "loop", "audio")
        .wire("probe", "audio", "dac", "audio_right")
}

/// Renders `blocks` of the baseline (no reload).
fn baseline(doc: &Doc, blocks: usize) -> (Vec<f32>, Vec<f32>) {
    let live = Live::start(doc);
    let out = live.render(blocks);
    live.stop();
    out
}

/// Adding a module to the loop is heard in the first block after the reload,
/// and not before. The probe's cable into the dac is new, so the right channel
/// ramps in linearly over `RAMP` frames (from `1/RAMP` at the first frame to
/// full level at the last) instead of stepping in, then follows the left
/// channel exactly.
#[test]
fn a_module_added_to_the_loop_is_heard_in_the_next_block() {
    let mut live = Live::start(&sine_loop(None, false));
    let (_, right_before) = live.render(PRE);
    live.reload(&with_probe(sine_loop(None, false)));
    let (left, right) = live.render(POST);
    live.stop();
    assert!(
        right_before.iter().all(|&v| v == 0.0),
        "the probe is silent before the reload"
    );
    let first = ..BLOCK;
    assert!(
        left[first].iter().any(|v| v.abs() > 1e-3),
        "the loop is sounding"
    );
    assert!(
        right[0] != 0.0,
        "the probe is heard from the first frame after the reload"
    );
    const {
        assert!(
            POST * BLOCK > RAMP,
            "the render must outlast the ramp to check the tail"
        )
    };
    // The expected ramp is the unity probe (= left) scaled by (i + 1) / RAMP.
    // Tolerance: left peaks below 1, so one f32 rounding of the product, or of
    // the gain, is about 6e-8; 1e-6 absolute leaves headroom for a few such
    // roundings while staying far below the smallest ramp step (left * 1/480,
    // about 1e-3 for an audible signal), so a wrong slope or offset fails.
    let expected: Vec<f32> = (0..RAMP)
        .map(|i| left[i] * ((i + 1) as f32 / RAMP as f32))
        .collect();
    assert_close(
        &right[..RAMP],
        &expected,
        1e-6,
        "the probe ramps in linearly over 10 ms",
    );
    assert_bits(
        &right[RAMP - 1..],
        &left[RAMP - 1..],
        "from the ramp's last frame the probe (unity) passes the delay's output",
    );
}

/// The same reload leaves the loop's output alone: no step beyond 1.5 times
/// the steady signal's, and (the inserted vca being unity) the very samples
/// of the render without the reload, so the loop kept its state and its length.
#[test]
fn a_module_added_to_the_loop_does_not_click_or_change_the_output() {
    let (steady, _) = baseline(&sine_loop(None, false), PRE + POST);
    let mut live = Live::start(&sine_loop(None, false));
    let (mut left, _) = live.render(PRE);
    live.reload(&with_probe(sine_loop(None, false)));
    left.extend(live.render(POST).0);
    live.stop();
    let limit = 1.5 * max_step(&steady);
    assert!(
        max_step(&left) <= limit,
        "a step of {} beats the limit {limit}",
        max_step(&left)
    );
    assert_bits(&left, &steady, "left, reloaded vs not reloaded");
}

/// Changing `max_time` rebuilds the delay (its line starts empty, as any
/// rebuilt module does). That must apply at the very next block and the loop
/// must then run exactly as a fresh one: the old wet signal glides out over
/// 10 ms beneath the new line coming in, which is silent for its first 48
/// frames, after which the sine returns through the exact loop. Bounds: no
/// step is more than the wet signal's own peak, and the oscillator, which is
/// not rebuilt, keeps its phase.
///
/// Assumption: an implementation that changed `max_time` in place (keeping
/// the line) is also acceptable: then the output must continue unchanged,
/// bit for bit.
#[test]
fn changing_max_time_applies_in_the_next_block_and_the_loop_resumes_exactly() {
    let mut live = Live::start(&sine_loop(None, true));
    let (mut left, mut dry) = live.render(PRE);
    live.reload(&sine_loop(Some(2.0), true));
    let (l, r) = live.render(POST);
    live.stop();
    left.extend(l);
    dry.extend(r);

    let start = PRE * BLOCK;
    let (steady_left, steady_dry) = baseline(&sine_loop(None, true), PRE + POST);
    assert_bits(
        &dry,
        &steady_dry,
        "the oscillator is untouched by the reload",
    );
    assert_bits(
        &left[..start],
        &steady_left[..start],
        "nothing changes before the reload",
    );

    // A rebuilt delay: empty line, then the exact loop over the dry sine.
    // Its output comes in over the ramp at each input it reaches, the dac's
    // and the loop vca's, while the old line's last value glides out there,
    // as a cable patched out and in again does: what is heard is the same
    // at both.
    let held = left[start - 1];
    let mut line = vec![0.0f32; left.len()];
    let mut rebuilt = left.clone();
    for n in start..left.len() {
        let echo = n - 48;
        line[n] = if echo < start {
            0.0
        } else {
            dry[echo] + rebuilt[echo] * 0.5
        };
        let gain = (n - start + 1).min(RAMP) as f32 / RAMP as f32;
        rebuilt[n] = line[n] * gain + held * (1.0 - gain);
    }
    let in_place = left[start..] == steady_left[start..];
    if !in_place {
        assert_close(&left[start..], &rebuilt[start..], 1e-6, "after the rebuild");
        let peak = steady_left[..start]
            .iter()
            .fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(
            max_step(&left) <= peak + 1e-6,
            "step {} exceeds the wet signal's peak {peak}",
            max_step(&left)
        );
    }
}
