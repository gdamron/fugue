//! A voiced instance whose gate input ends a block NaN, 0, 1: NaN fires
//! no note-off, so the strike on the last frame steals the voice still
//! gated and its gate dips there, rising at the next block's start. The
//! instance plays it, resting or not, exactly as it would have.

use serde_json::json;

use super::rest_tests::{BLOCK, RATE};
use crate::{
    GraphModule, Invention, Module, ModuleBuildResult, ModuleFactory, ModuleRegistry, RenderEngine,
    MAX_BLOCK,
};

/// Plays `script` on `gate`, one frame after another, holding its last
/// value once it ends.
struct Scripted {
    script: Vec<f32>,
    at: usize,
    out: [f32; MAX_BLOCK],
}

impl Module for Scripted {
    fn name(&self) -> &str {
        "Scripted"
    }

    fn process(&mut self, frames: usize) -> bool {
        for x in &mut self.out[..frames] {
            *x = self.script[self.at.min(self.script.len() - 1)];
            self.at += 1;
        }
        true
    }

    fn inputs(&self) -> &[&str] {
        &[]
    }

    fn outputs(&self) -> &[&str] {
        &["gate"]
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        &mut []
    }

    fn output_block(&self, _index: usize) -> &[f32] {
        &self.out
    }

    fn set_input(&mut self, port: &str, _value: f32) -> Result<(), String> {
        Err(format!("no input '{port}'"))
    }

    fn get_output(&self, _port: &str) -> Result<f32, String> {
        Ok(self.out[0])
    }
}

struct ScriptedFactory(Vec<f32>);

impl ModuleFactory for ScriptedFactory {
    fn type_id(&self) -> &'static str {
        "scripted"
    }

    fn build(
        &self,
        _sample_rate: u32,
        _config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(Scripted {
                script: self.0.clone(),
                at: 0,
                out: [0.0; MAX_BLOCK],
            })),
            handles: Vec::new(),
            control_surface: None,
            sink: None,
        })
    }
}

/// A struck voice (its envelope's sustain at zero) as `voices` voices of
/// one instance, gated by the script.
fn piece(voices: usize) -> Invention {
    let voice = json!({ "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 220 } },
            { "id": "env", "type": "adsr",
              "config": { "attack": 0.001, "decay": 0.005, "sustain": 0.0, "release": 0.001 } },
            { "id": "amp", "type": "vca" }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "amp", "to_port": "audio" },
            { "from": "env", "from_port": "envelope", "to": "amp", "to_port": "level" }
        ],
        "inputs": [{ "name": "gate", "to": "env", "to_port": "gate" }],
        "outputs": [{ "name": "out", "from": "amp", "from_port": "audio" }] });
    serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{ "name": "voice", "definition": voice }],
        "modules": [
            { "id": "script", "type": "scripted" },
            { "id": "v", "type": "voice", "config": { "voice_count": voices } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "script", "from_port": "gate", "to": "v", "to_port": "gate" },
            { "from": "v", "from_port": "out", "to": "dac", "to_port": "audio_left" }
        ]
    }))
    .unwrap()
}

/// What the piece plays over `blocks` blocks, resting or not, and how many
/// blocks an instance rested through.
fn render(voices: usize, script: &[f32], resting: bool, blocks: usize) -> (Vec<f32>, usize) {
    let mut registry = ModuleRegistry::default();
    registry.register(ScriptedFactory(script.to_vec()));
    let mut engine = RenderEngine::new(RATE);
    engine.set_resting(resting);
    engine.load_with(piece(voices), registry).unwrap();
    engine.set_block_size(BLOCK);
    let (mut out, mut rested) = (Vec::new(), 0);
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..blocks {
        engine.render_interleaved(&mut block).unwrap();
        out.extend(block.iter().step_by(2));
        rested += engine.resting_instances();
    }
    (out, rested)
}

/// A note held through a long silence, then a block ending NaN, 0, 1, the
/// gate held after it; then a note-off, a rest and the same again.
fn script() -> Vec<f32> {
    let mut script = Vec::new();
    for _ in 0..2 {
        script.extend([1.0; BLOCK * 30]);
        script.extend([1.0; BLOCK - 3]);
        script.extend([f32::NAN, 0.0, 1.0]);
        script.extend([1.0; BLOCK * 30]);
        script.extend([0.0; BLOCK * 30]);
    }
    script
}

#[test]
fn a_block_ending_nan_zero_one_plays_alike_resting_or_not() {
    let script = script();
    for voices in [1, 2] {
        let (off, _) = render(voices, &script, false, 200);
        let (on, rested) = render(voices, &script, true, 200);
        assert!(off.iter().any(|&x| x != 0.0), "{voices} voices play");
        assert!(rested > 0, "{voices} voices rested");
        assert_eq!(on, off, "{voices} voices");
    }
}
