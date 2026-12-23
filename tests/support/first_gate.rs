//! A clock driving a sequencer, recorded through the dac: the clock's gate
//! on the left channel and the sequencer's on the right, read step by step.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use serde_json::{json, Value};

#[path = "document.rs"]
mod document;
#[path = "signal.rs"]
mod signal;

use document::conn;
pub use signal::rises;

pub const RATE: u32 = 48_000;
/// Gate lengths are checked to this many samples: sequencers measure a step
/// as the whole number of samples between clock edges, which varies by one
/// at fractional tempos.
pub const TOLERANCE: i64 = 2;

#[derive(Clone, Copy, Debug)]
pub enum Module {
    Step,
    Cell,
}

/// `module` playing the steps of `pattern`, clocked by `port` of a clock at
/// `bpm`.
pub fn document(
    module: Module,
    (bpm, port): (f64, &str),
    gate_length: f64,
    pattern: Vec<Value>,
) -> Value {
    let mut config = json!({
        "root_note": 60, "step_count": pattern.len(), "gate_length": gate_length
    });
    let kind = match module {
        Module::Step => {
            config["pattern"] = json!(pattern);
            "step_sequencer"
        }
        Module::Cell => {
            config["cells"] = json!([pattern]);
            "cell_sequencer"
        }
    };
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": bpm } },
            { "id": "seq", "type": kind, "config": config },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            conn("clock", port, "seq", "clock"),
            conn("clock", port, "dac", "audio_left"),
            conn("seq", "gate", "dac", "audio_right")
        ]
    })
}

/// What the dac sent: the clock's gate and the sequencer's gate.
pub struct Recording {
    pub clock: Vec<f32>,
    pub gate: Vec<f32>,
}

/// One step as the recording shows it.
#[derive(Debug)]
pub struct Step {
    /// The clock edge that starts the step, and the one that ends it.
    pub edge: usize,
    pub next_edge: usize,
    /// The step's gate, or what is wrong: a gate that ran into the next edge
    /// shows as no rise there.
    pub gate: Result<Gate, String>,
}

/// Where the sequencer's gate rose, and for how many samples it was high.
#[derive(Clone, Copy, Debug)]
pub struct Gate {
    pub rise: usize,
    pub high: usize,
}

impl Step {
    pub fn length(&self) -> usize {
        self.next_edge - self.edge
    }
}

/// Every step between the first and the last clock edge recorded.
pub fn steps(rec: &Recording) -> Vec<Step> {
    let gates = rises(&rec.gate);
    let step = |edges: &[usize]| {
        let (edge, next_edge) = (edges[0], edges[1]);
        let within: Vec<usize> = (gates.iter().copied())
            .filter(|&g| g + TOLERANCE as usize >= edge && g < next_edge)
            .collect();
        let gate = match within[..] {
            [rise] => Ok(Gate {
                rise,
                high: rec.gate[rise..].iter().take_while(|&&s| s > 0.5).count(),
            }),
            _ => Err(format!(
                "expected one gate rise in {edge}..{next_edge}, found {within:?} \
                 (a gate still high at the next edge hides that step's rise)"
            )),
        };
        Step {
            edge,
            next_edge,
            gate,
        }
    };
    rises(&rec.clock).windows(2).map(step).collect()
}
