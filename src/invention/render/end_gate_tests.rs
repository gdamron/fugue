//! Where a one-shot piece ends, by its `ended` gate and by its control.

use super::tests::SIMPLE_INVENTION;
use super::RenderEngine;

/// Clock at 22_500 BPM = 128 samples per beat at 48 kHz; a 4-step one_shot
/// pattern therefore ends exactly at frame 4 * 128 = 512.
pub(super) const ONE_SHOT_INVENTION: &str = r#"{
    "version": "1.0.0",
    "title": "one-shot-render-test",
    "modules": [
        { "id": "clock", "type": "clock", "config": { "bpm": 22500.0 } },
        {
            "id": "seq",
            "type": "step_sequencer",
            "config": {
                "step_count": 4,
                "mode": "one_shot",
                "pattern": [ { "note": 0 }, { "note": 2 }, { "note": 4 }, { "note": 5 } ]
            }
        },
        { "id": "osc", "type": "oscillator", "config": { "waveform": "sine" } },
        { "id": "vca", "type": "vca" },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "clock", "from_port": "beat", "to": "seq", "to_port": "clock" },
        { "from": "seq", "from_port": "frequency", "to": "osc", "to_port": "frequency" },
        { "from": "seq", "from_port": "gate", "to": "vca", "to_port": "level" },
        { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
        { "from": "vca", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

/// Renders block-by-block until the ended gate fires; returns the absolute end
/// frame.
pub(super) fn render_until_end(engine: &mut RenderEngine, source: Option<&str>) -> usize {
    let block = engine.block_size();
    let mut buffer = vec![0.0f32; block * 2];
    let mut done = 0usize;
    loop {
        engine.render_interleaved(&mut buffer).unwrap();
        if let Some(frame) = engine.scan_end_gate(source, block).unwrap() {
            return done + frame;
        }
        done += block;
        assert!(done < 48_000, "end gate never fired");
    }
}

#[test]
fn scan_end_gate_finds_the_exact_end_frame() {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(ONE_SHOT_INVENTION).unwrap();

    // The clock pre-increments its sample counter before computing outputs,
    // so beat edges land at frames 0, 127, 255, 383, 511 (the first period
    // is one sample shorter). The 5th edge — the one that completes the
    // 4-step one_shot pattern — is therefore frame 511.
    let end_frame = render_until_end(&mut engine, None);
    assert_eq!(end_frame, 511, "4 steps at 128 samples per beat");

    // Naming the source module yields the same result.
    engine.reset().unwrap();
    let end_frame = render_until_end(&mut engine, Some("seq"));
    assert_eq!(end_frame, 511);
}

#[test]
fn scan_end_gate_finds_a_cell_sequencers_end() {
    let invention = ONE_SHOT_INVENTION
        .replace("step_sequencer", "cell_sequencer")
        .replace(
            r#""pattern": [ { "note": 0 }, { "note": 2 }, { "note": 4 }, { "note": 5 } ]"#,
            r#""cells": [[ { "note": 0 }, { "note": 2 }, { "note": 4 }, { "note": 5 } ]]"#,
        );
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&invention).unwrap();
    assert_eq!(render_until_end(&mut engine, None), 511);
}

#[test]
fn only_ended_counts_as_an_end_gate() {
    assert!(crate::invention::graph::ended::is_end_output("ended"));
    // The sample modules name a one-sample pulse `end`; it is no end of piece.
    assert!(!crate::invention::graph::ended::is_end_output("end"));
}

#[test]
fn scan_end_gate_rejects_bad_sources_and_endless_graphs() {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(ONE_SHOT_INVENTION).unwrap();
    let block = engine.block_size();
    let mut buffer = vec![0.0f32; block * 2];
    engine.render_interleaved(&mut buffer).unwrap();

    let err = engine.scan_end_gate(Some("nope"), block).unwrap_err();
    assert!(err.to_string().contains("unknown end source"), "{}", err);
    let err = engine.scan_end_gate(Some("osc"), block).unwrap_err();
    assert!(err.to_string().contains("has no 'ended' output"), "{}", err);

    // A graph with no end-capable module refuses --to-end semantics.
    let mut endless = RenderEngine::new(48_000);
    endless.load_json(SIMPLE_INVENTION).unwrap();
    endless.render_interleaved(&mut buffer).unwrap();
    let err = endless.scan_end_gate(None, block).unwrap_err();
    assert!(err.to_string().contains("never stop"), "{}", err);
}

#[test]
fn a_sample_players_end_pulse_is_not_a_piece_ending_gate() {
    // `sample_player` and `sample_slicer` name their one-sample pulse `end`;
    // only a latched `ended` output ends a render.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kick.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    (0..8).for_each(|_| writer.write_sample(1000_i16).unwrap());
    writer.finalize().unwrap();
    let document = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "kick", "type": "sample_player",
              "config": { "asset": path.to_str().unwrap(), "autoplay": true } },
            { "id": "slicer", "type": "sample_slicer",
              "config": { "asset": path.to_str().unwrap(),
                          "slices": [{ "start_frames": 0, "end_frames": 4 }] } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "kick", "from_port": "audio_left", "to": "dac", "to_port": "audio" }
        ]
    });
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    let block = engine.block_size();
    let mut buffer = vec![0.0f32; block * 2];
    engine.render_interleaved(&mut buffer).unwrap();

    let err = engine.scan_end_gate(None, block).unwrap_err();
    assert!(err.to_string().contains("never stop"), "{err}");
    for id in ["kick", "slicer"] {
        let err = engine.scan_end_gate(Some(id), block).unwrap_err();
        assert!(err.to_string().contains("has no 'ended' output"), "{err}");
    }
}

#[test]
fn end_gate_render_is_deterministic() {
    let render_once = || {
        let mut engine = RenderEngine::new(48_000);
        engine.load_json(ONE_SHOT_INVENTION).unwrap();
        let block = engine.block_size();
        let mut buffer = vec![0.0f32; block * 2];
        let mut collected = Vec::new();
        for _ in 0..(1024 / block).max(8) {
            engine.render_interleaved(&mut buffer).unwrap();
            collected.extend_from_slice(&buffer);
        }
        collected
    };
    assert_eq!(render_once(), render_once(), "same invention, same bytes");
}

#[test]
fn end_reached_observes_the_ended_control() {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(ONE_SHOT_INVENTION).unwrap();
    let block = engine.block_size();
    let mut buffer = vec![0.0f32; block * 2];

    assert!(!engine.end_reached(None).unwrap(), "not ended at load");
    assert!(!engine.end_reached(Some("seq")).unwrap());

    // Render past the piece's end (frame 511) and observe via controls.
    for _ in 0..(1024 / block).max(16) {
        engine.render_interleaved(&mut buffer).unwrap();
    }
    assert!(engine.end_reached(None).unwrap(), "ended after playthrough");
    assert!(engine.end_reached(Some("seq")).unwrap());

    // Error surfaces mirror scan_end_gate's.
    let err = engine.end_reached(Some("osc")).unwrap_err();
    assert!(err.contains("no 'ended' control"), "{}", err);
    let err = engine.end_reached(Some("nope")).unwrap_err();
    assert!(err.contains("unknown end source"), "{}", err);

    let mut endless = RenderEngine::new(48_000);
    endless.load_json(SIMPLE_INVENTION).unwrap();
    let err = endless.end_reached(None).unwrap_err();
    assert!(err.contains("never stop"), "{}", err);
}
