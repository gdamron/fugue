//! What reaches the device: pieces with known levels, rendered offline and
//! captured live, and the device clamp as a reference.

use fugue::{Invention, RenderEngine, RunningInvention};
use serde_json::{json, Value};

#[path = "pump.rs"]
mod pump;

pub use pump::RATE;
use pump::{Pump, BLOCK};

/// The largest `f32` below 1.0: where the live device clamp stops.
pub const MAX_BELOW_ONE: f32 = 1.0 - f32::EPSILON / 2.0;

/// What the live device writes for a sample the graph produced.
pub fn device(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, MAX_BELOW_ONE)
    } else {
        0.0
    }
}

pub fn wire(from: &str, to: &str) -> Value {
    json!({ "from": from, "from_port": "audio", "to": to, "to_port": "audio" })
}

pub fn osc(waveform: &str, frequency: f64) -> Value {
    json!({ "id": "osc", "type": "oscillator",
            "config": { "waveform": waveform, "frequency": frequency } })
}

pub fn dac(soft_clip: bool) -> Value {
    json!({ "id": "dac", "type": "dac", "config": { "soft_clip": soft_clip } })
}

pub fn document(modules: Vec<Value>, connections: Vec<Value>) -> String {
    json!({ "version": "1.0.0", "modules": modules, "connections": connections }).to_string()
}

/// An oscillator through one gain stage into a dac without soft clip.
pub fn tone(waveform: &str, frequency: f64, decibels: f64) -> String {
    document(
        vec![
            osc(waveform, frequency),
            json!({ "id": "gain", "type": "gain", "config": { "decibels": decibels } }),
            dac(false),
        ],
        vec![wire("osc", "gain"), wire("gain", "dac")],
    )
}

/// A sine into 33 gain stages at +24 dB: the last overflows to infinity over
/// the loud part of each cycle and is silenced by the dac, while samples
/// near each zero crossing stay finite but enormous.
pub fn overflowing_chain() -> String {
    let mut modules = vec![osc("sine", 997.0), dac(false)];
    let mut connections = vec![wire("osc", "g0")];
    for i in 0..33 {
        modules
            .push(json!({ "id": format!("g{i}"), "type": "gain", "config": { "decibels": 24.0 } }));
        if i > 0 {
            connections.push(wire(&format!("g{}", i - 1), &format!("g{i}")));
        }
    }
    connections.push(wire("g32", "dac"));
    document(modules, connections)
}

/// `frames` frames rendered offline, seeded, in buffers of `chunk` frames
/// (the last one shorter), as interleaved stereo.
pub fn offline(json: &str, frames: usize, chunk: usize) -> Vec<f32> {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(1));
    engine.load_json(json).unwrap();
    let mut all = Vec::with_capacity(frames * 2);
    let mut done = 0;
    while done < frames {
        let n = chunk.min(frames - done);
        let mut out = vec![f32::NAN; n * 2];
        assert_eq!(engine.render_interleaved(&mut out).unwrap(), n);
        all.extend(out);
        done += n;
    }
    all
}

/// A piece playing live, driven like a device callback. What it captures is
/// what the graph hands the device, before the device writes it out.
pub struct Live {
    pub running: RunningInvention,
    pump: Pump,
}

impl Live {
    pub fn start(json: &str) -> Live {
        let (running, pump) = pump::play(Invention::from_json(json).unwrap());
        Live { running, pump }
    }

    /// `frames` frames (a multiple of 64) in callbacks of 64, interleaved.
    pub fn capture(&self, frames: usize) -> Vec<f32> {
        assert_eq!(frames % BLOCK, 0);
        self.pump.interleaved(frames / BLOCK)
    }
}
