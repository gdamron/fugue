//! Pausing on the rig over both ways of rendering, the documents, and the
//! measurements.

use fugue::rpc::{ControlTiming, ControlWhen};
use fugue::{ControlValue, ControlWrite, RuntimeStatus};
use serde_json::{json, Value};

#[path = "../support/either_way.rs"]
mod either_way;

use either_way::parse;
pub use either_way::{Mode, Rig, BLOCK, MODES, RATE};

/// A sine of exactly 256 samples a cycle.
pub const TONE_HZ: f64 = 187.5;
/// Frames of steady tone before a pause: 64 + 256 * 20.
pub const BEFORE: usize = 64 + 256 * 20;
/// By this many frames after a pause call the fade (480 frames) has ended,
/// allowing one block to start it and one more to begin the hold.
pub const HOLD_BY: usize = 640;
/// A clock at this tempo counts a beat every 6400 samples (100 blocks).
pub const BPM: f64 = 450.0;
pub const BEAT: usize = 100 * BLOCK;

impl Rig {
    pub fn pause(&self) {
        match self {
            Rig::Offline(e) => e.pause(),
            Rig::Live(running, _) => running.pause(),
        }
    }

    pub fn resume(&self) {
        match self {
            Rig::Offline(e) => e.resume(),
            Rig::Live(running, _) => running.resume(),
        }
    }

    pub fn is_paused(&self) -> bool {
        match self {
            Rig::Offline(e) => e.is_paused(),
            Rig::Live(running, _) => running.is_paused(),
        }
    }

    pub fn status(&self) -> RuntimeStatus {
        match self {
            Rig::Offline(e) => e.full_snapshot().status,
            Rig::Live(running, _) => running.full_snapshot().status,
        }
    }

    /// Reloads the running invention with `doc`.
    pub fn reload(&mut self, doc: &Value) {
        self.running().reload(parse(doc)).expect("reloads");
    }

    /// Writes `value` to `module`'s `key` at `when`.
    pub fn timed(&mut self, module: &str, key: &str, value: f32, when: ControlWhen) {
        let timing = ControlTiming {
            when: Some(when),
            ttl_ms: None,
        };
        let number = ControlValue::Number(value);
        let write = ControlWrite {
            timing,
            ..ControlWrite::performed(module, key, number)
        };
        let acks = self.running().write_controls(&[write]);
        assert!(acks.error.is_none(), "{:?}", acks.error);
    }

    /// Unloads the piece, as the daemon does.
    pub fn unload(self) {
        match self {
            Rig::Live(running, _) => running.stop(),
            Rig::Offline(_) => panic!("live only"),
        }
    }
}

// -- documents ---------------------------------------------------------------

/// A sine at `hz` into the dac, and a clock at `BPM`; the sine is wired in
/// unless `wired` is false.
pub fn document(hz: f64, wired: bool) -> Value {
    let connections = if wired {
        json!([{ "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }])
    } else {
        json!([])
    };
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": hz } },
            { "id": "clock", "type": "clock", "config": { "bpm": BPM } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": connections
    })
}

// -- measurements --------------------------------------------------------------

/// The largest |y[i] - y[i-1]| for i in `from..y.len()`.
pub fn max_step(y: &[f32], from: usize) -> f32 {
    (from.max(1)..y.len())
        .map(|i| (y[i] - y[i - 1]).abs())
        .fold(0.0, f32::max)
}

pub fn max_abs(y: &[f32]) -> f32 {
    y.iter().fold(0.0, |m, v| m.max(v.abs()))
}

pub fn all_zero(y: &[f32]) -> bool {
    y.iter().all(|v| *v == 0.0)
}

/// How many times the signal changes sign.
pub fn crossings(y: &[f32]) -> usize {
    y.windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count()
}
