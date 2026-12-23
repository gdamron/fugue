//! A clock driving a sequencer at a steady tempo, recorded on both surfaces.

use serde_json::{json, Value};

#[path = "../support/first_gate.rs"]
mod first_gate;
#[path = "../support/offline.rs"]
mod offline;
#[path = "../support/pump.rs"]
mod pump;

use first_gate::{Gate, Recording, Step, RATE};
pub use first_gate::{Module, TOLERANCE};
use pump::BLOCK;

/// Steps in the pattern.
pub const STEPS: usize = 4;
/// Passes of the pattern that are recorded.
pub const PASSES: usize = 4;

#[derive(Clone, Copy, Debug)]
pub enum Surface {
    Offline,
    Live,
}

/// One piece: tempo, the clock output that drives the sequencer, the
/// sequencer's own gate length and an optional gate length for each step.
#[derive(Clone, Debug)]
pub struct Case {
    pub bpm: f64,
    pub port: &'static str,
    pub gate_length: f64,
    pub per_step: Option<[f64; STEPS]>,
}

impl Case {
    pub fn plain(bpm: f64, port: &'static str, gate_length: f64) -> Self {
        Case {
            bpm,
            port,
            gate_length,
            per_step: None,
        }
    }

    pub fn per_step(bpm: f64, port: &'static str, default: f64, lengths: [f64; STEPS]) -> Self {
        Case {
            bpm,
            port,
            gate_length: default,
            per_step: Some(lengths),
        }
    }

    /// The gate length (a fraction of the step) step `i` of the pattern has.
    pub fn length_of(&self, i: usize) -> f64 {
        self.per_step.map_or(self.gate_length, |l| l[i % STEPS])
    }

    fn document(&self, module: Module) -> Value {
        let steps: Vec<Value> = (0..STEPS)
            .map(|i| {
                let mut step = json!({ "note": (i as i64) * 2 });
                if self.per_step.is_some() {
                    step["gate_length"] = json!(self.length_of(i));
                }
                step
            })
            .collect();
        first_gate::document(module, (self.bpm, self.port), self.gate_length, steps)
    }

    /// Samples in one step at this tempo, on average.
    fn step_samples(&self) -> f64 {
        let per_beat = match self.port {
            "beat" => 1.0,
            "beat_x2" => 2.0,
            "beat_x4" => 4.0,
            other => panic!("unsupported clock port {other}"),
        };
        RATE as f64 * 60.0 / (self.bpm * per_beat)
    }

    /// Frames to record: every pass, plus two and a half steps so the last
    /// step's length is measured by the edge that ends it.
    fn frames(&self) -> usize {
        (self.step_samples() * ((STEPS * PASSES) as f64 + 2.5)) as usize
    }
}

pub fn record(case: &Case, module: Module, surface: Surface) -> Recording {
    let document = case.document(module);
    let frames = case.frames();
    let (clock, gate) = match surface {
        Surface::Offline => offline::render(&mut offline::engine(&document), frames),
        Surface::Live => {
            let (running, pump) = pump::play(serde_json::from_value(document).unwrap());
            let played = pump.render(frames.div_ceil(BLOCK));
            running.stop();
            played
        }
    };
    Recording { clock, gate }
}

/// Every step of every pass with its gate, in order, or what is wrong with
/// the recording.
pub fn steps(rec: &Recording) -> Result<Vec<(Step, Gate)>, String> {
    let (steps, total) = (first_gate::steps(rec), STEPS * PASSES);
    if steps.len() < total {
        return Err(format!("only {} steps recorded", steps.len()));
    }
    let gated = |(k, step): (usize, Step)| match step.gate.clone() {
        Ok(gate) => Ok((step, gate)),
        Err(e) => Err(format!("step {k}: {e}")),
    };
    steps
        .into_iter()
        .take(total)
        .enumerate()
        .map(gated)
        .collect()
}
