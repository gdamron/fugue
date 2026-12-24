//! Block-size invariance tests for the block-based signal graph.
//!
//! Processing the same invention with different block sizes must produce
//! identical audio: acyclic modules run a whole block at a time, while feedback
//! cycles fall back to sample-by-sample so a back-edge always observes a true
//! one-sample delay regardless of where block boundaries land.

#[path = "support/document.rs"]
mod document;
#[path = "support/offline.rs"]
mod offline;
#[path = "support/signal.rs"]
mod signal;

use document::conn;
use fugue::MAX_BLOCK;
use serde_json::{json, Value};
use signal::assert_identical;

/// Renders `frames` stereo frames of `json` at the given `block_size`.
fn render_at(json: &str, frames: usize, block_size: usize) -> Vec<f32> {
    let mut engine = offline::engine_from(json, None);
    engine.set_block_size(block_size);
    offline::interleaved(&mut engine, frames)
}

/// An acyclic voice: clock → adsr → vca.cv, lfo → osc.fm, osc → filter → vca → dac.
const ACYCLIC_INVENTION: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "clock", "type": "clock", "config": { "bpm": 128.0, "gate_length": 0.4 } },
        { "id": "lfo", "type": "lfo", "config": { "rate": 5.0, "waveform": "triangle" } },
        { "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth", "frequency": 220.0, "frequency_mod_depth": 40.0 } },
        { "id": "adsr", "type": "adsr", "config": { "attack": 0.005, "decay": 0.1, "sustain": 0.6, "release": 0.2 } },
        { "id": "filter", "type": "filter", "config": { "filter_type": "lowpass", "cutoff": 1200.0, "resonance": 0.4 } },
        { "id": "vca", "type": "vca", "config": { "level": 0.0 } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": true } }
    ],
    "connections": [
        { "from": "lfo", "from_port": "bipolar", "to": "osc", "to_port": "frequency_mod" },
        { "from": "osc", "from_port": "audio", "to": "filter", "to_port": "audio" },
        { "from": "clock", "from_port": "beat", "to": "adsr", "to_port": "gate" },
        { "from": "adsr", "from_port": "envelope", "to": "vca", "to_port": "level" },
        { "from": "filter", "from_port": "audio", "to": "vca", "to_port": "audio" },
        { "from": "vca", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

/// A feedback patch: osc1 ↔ osc2 cross-FM (a 2-node SCC), osc1 → dac.
const FEEDBACK_INVENTION: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc1", "type": "oscillator", "config": { "waveform": "sine", "frequency": 220.0, "frequency_mod_depth": 80.0 } },
        { "id": "osc2", "type": "oscillator", "config": { "waveform": "sine", "frequency": 110.0, "frequency_mod_depth": 80.0 } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "osc1", "from_port": "audio", "to": "osc2", "to_port": "frequency_mod" },
        { "from": "osc2", "from_port": "audio", "to": "osc1", "to_port": "frequency_mod" },
        { "from": "osc1", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

/// A multi-source mix into one DAC port must sum (not last-source-wins).
const MIX_INVENTION: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc1", "type": "oscillator", "config": { "waveform": "sine", "frequency": 330.0 } },
        { "id": "osc2", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "osc1", "from_port": "audio", "to": "dac", "to_port": "audio" },
        { "from": "osc2", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

#[test]
fn acyclic_render_is_block_size_invariant() {
    let frames = 4096;
    let baseline = render_at(ACYCLIC_INVENTION, frames, 1);
    for &block in &[2usize, 31, 64, 128, 512, 1024] {
        let other = render_at(ACYCLIC_INVENTION, frames, block);
        assert_identical(&baseline, &other, &format!("acyclic block={block}"));
    }
    // Sanity: the render actually produced signal.
    assert!(baseline.iter().any(|s| s.abs() > 0.0));
}

#[test]
fn feedback_render_is_block_size_invariant() {
    let frames = 4096;
    let baseline = render_at(FEEDBACK_INVENTION, frames, 1);
    for &block in &[2usize, 17, 64, 128, 512] {
        let other = render_at(FEEDBACK_INVENTION, frames, block);
        assert_identical(&baseline, &other, &format!("feedback block={block}"));
    }
    assert!(baseline.iter().any(|s| s.abs() > 0.0));
}

#[test]
fn multiple_sources_into_one_port_sum() {
    let frames = 256;
    // Two oscillators summed into the DAC's `audio` port. Compared against each
    // rendered alone, the combined render should equal the sum per frame, as
    // the device clamp writes it.
    let combined = render_at(MIX_INVENTION, frames, 64);

    let only1 = render_at(
        r#"{ "version": "1.0.0",
             "modules": [
                { "id": "osc1", "type": "oscillator", "config": { "waveform": "sine", "frequency": 330.0 } },
                { "id": "dac", "type": "dac", "config": { "soft_clip": false } } ],
             "connections": [ { "from": "osc1", "from_port": "audio", "to": "dac", "to_port": "audio" } ] }"#,
        frames,
        64,
    );
    let only2 = render_at(
        r#"{ "version": "1.0.0",
             "modules": [
                { "id": "osc2", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
                { "id": "dac", "type": "dac", "config": { "soft_clip": false } } ],
             "connections": [ { "from": "osc2", "from_port": "audio", "to": "dac", "to_port": "audio" } ] }"#,
        frames,
        64,
    );

    for i in 0..combined.len() {
        let expected = (only1[i] + only2[i]).clamp(-1.0, 1.0 - f32::EPSILON / 2.0);
        assert!(
            (combined[i] - expected).abs() < 1e-6,
            "sample {i}: sources did not sum ({} vs {})",
            combined[i],
            expected
        );
    }
}

/// A noise and an oscillator through a development holding a loop, into two
/// vcas that feed each other, with sources waiting to be patched.
fn piece_to_edit() -> Value {
    let vca =
        |id: &str, level: f32| json!({ "id": id, "type": "vca", "config": { "level": level } });
    let osc = |id: &str, frequency: f32| {
        json!({ "id": id, "type": "oscillator",
                "config": { "waveform": "sine", "frequency": frequency } })
    };
    let audio = |from: &str, to: &str| conn(from, "audio", to, "audio");
    json!({
        "version": "1.0.0",
        "developments": [{
            "name": "ring",
            "definition": {
                "version": "1.0.0",
                "inputs": [{ "name": "in", "to": "sum", "to_port": "audio" }],
                "outputs": [{ "name": "out", "from": "sum", "from_port": "audio" }],
                "modules": [vca("sum", 1.0), vca("again", 0.4)],
                "connections": [audio("sum", "again"), audio("again", "sum")]
            }
        }],
        "modules": [
            { "id": "noise", "type": "noise", "config": { "seed": 3, "level": 0.1 } },
            osc("low", 110.0), osc("high", 990.0),
            vca("quiet", 0.2), vca("quieter", 0.1),
            { "id": "ring", "type": "ring" },
            vca("a", 0.6), vca("b", 0.6),
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            conn("noise", "white", "ring", "in"),
            audio("low", "quiet"), audio("high", "quieter"),
            conn("ring", "out", "a", "audio"), audio("quiet", "a"),
            audio("a", "b"), audio("b", "a"),
            audio("a", "dac"), audio("b", "dac")
        ]
    })
}

/// Cables patched in and out as it plays ramp and glide the same whatever
/// the block size, into a module run a block at a time (the dac), into one
/// of a loop run a frame at a time (`a`) and into a development.
#[test]
fn a_piece_edited_as_it_plays_is_block_size_invariant() {
    // Shorter than the ten milliseconds an edit takes, so edits overlap.
    const BETWEEN: usize = 448;
    let play = |block: usize| {
        let mut engine = offline::engine(&piece_to_edit());
        engine.set_block_size(block);
        let mut out = offline::interleaved(&mut engine, BETWEEN);
        for (patch, from, to, port) in [
            (true, "quieter", "dac", "audio"),
            (true, "quieter", "a", "audio"),
            (true, "quieter", "ring", "in"),
            (false, "quiet", "a", "audio"),
            (false, "quieter", "dac", "audio"),
            (false, "a", "dac", "audio"),
            (false, "b", "dac", "audio"),
            (true, "a", "dac", "audio"),
        ] {
            let edited = if patch {
                engine.connect(from, "audio", to, port)
            } else {
                engine.disconnect(from, "audio", to, port)
            };
            edited.unwrap_or_else(|e| panic!("{from} to {to}, patched {patch}: {e}"));
            out.extend(offline::interleaved(&mut engine, BETWEEN));
        }
        out.extend(offline::interleaved(&mut engine, 2 * MAX_BLOCK));
        out
    };
    let baseline = play(1);
    assert!(baseline.iter().any(|s| s.abs() > 0.05));
    for block in [7, 64, MAX_BLOCK] {
        assert_identical(&baseline, &play(block), &format!("edited block={block}"));
    }
}
