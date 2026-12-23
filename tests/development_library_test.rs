use std::path::PathBuf;

use fugue::{Invention, InventionBuilder, RenderEngine};

const SAMPLE_RATE: u32 = 48_000;

fn development_path(file_name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("developments")
        .join(file_name)
}

#[test]
fn voice_library_presets_load_as_standalone_developments() {
    for file_name in [
        "piano.json",
        "marimba.json",
        "vibraphone.json",
        "pluck.json",
        "pad.json",
    ] {
        let path = development_path(file_name);
        let invention = Invention::from_file(path.to_str().unwrap()).unwrap();

        assert!(
            invention.is_development(),
            "{file_name} should be a development"
        );
        assert_eq!(
            invention.inputs.len(),
            3,
            "{file_name} should expose three inputs"
        );
        assert_eq!(invention.inputs[0].name, "frequency");
        assert_eq!(invention.inputs[1].name, "gate");
        assert_eq!(
            invention.inputs[2].name, "pedal",
            "{file_name} should route a pedal input to its sustain module"
        );
        assert_eq!(
            invention.outputs.len(),
            1,
            "{file_name} should expose one output"
        );
        assert_eq!(invention.outputs[0].name, "audio");

        InventionBuilder::new(SAMPLE_RATE).build(invention).unwrap();
    }
}

/// A composite (DevelopmentModule) voice must render identically regardless of
/// block size: its internal sub-graph is processed full-block for acyclic
/// voices, and that must match the per-sample result.
#[test]
fn development_voice_block_size_parity() {
    // Marimba voice (adsr/filter/oscillator/vca — deterministic, no RNG) driven
    // by a clock gate; frequency input left unconnected so the oscillator's
    // control default is used.
    let marimba = std::fs::read_to_string(development_path("marimba.json")).unwrap();
    let json = format!(
        r#"{{
            "version": "1.0.0",
            "developments": [ {{ "name": "marimba_voice", "definition": {marimba} }} ],
            "modules": [
                {{ "id": "clock", "type": "clock", "config": {{ "bpm": 140.0, "gate_length": 0.5 }} }},
                {{ "id": "voice", "type": "marimba_voice", "config": {{}} }},
                {{ "id": "dac", "type": "dac", "config": {{ "soft_clip": false }} }}
            ],
            "connections": [
                {{ "from": "clock", "from_port": "beat", "to": "voice", "to_port": "gate" }},
                {{ "from": "voice", "from_port": "audio", "to": "dac", "to_port": "audio" }}
            ]
        }}"#
    );

    let render = |block: usize| -> Vec<f32> {
        let mut engine = RenderEngine::new(SAMPLE_RATE);
        engine.load_json(&json).unwrap();
        engine.set_block_size(block);
        let mut out = vec![0.0f32; 4096 * 2];
        engine.render_interleaved(&mut out).unwrap();
        out
    };

    let per_sample = render(1);
    for &block in &[2usize, 64, 512] {
        let blocked = render(block);
        for (i, (x, y)) in per_sample.iter().zip(blocked.iter()).enumerate() {
            assert_eq!(
                x, y,
                "voice sample {i} differs between block 1 and {block} — \
                 DevelopmentModule block path diverged"
            );
        }
    }
    assert!(per_sample.iter().any(|s| s.abs() > 0.0), "voice was silent");
}
