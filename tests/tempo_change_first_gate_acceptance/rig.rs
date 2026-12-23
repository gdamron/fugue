//! A clock driving a sequencer whose tempo changes mid-piece, recorded
//! through the dac: the clock's gate on the left channel and the
//! sequencer's gate on the right. The change is a write to the clock's `bpm`
//! control and nothing else.

use fugue::rpc::{ControlTiming, ControlWhen};
use fugue::{ControlValue, ControlWrite, ControlWriteIntent};
use serde_json::{json, Value};

#[path = "../support/first_gate.rs"]
mod first_gate;
#[path = "../support/offline.rs"]
mod offline;
#[path = "../support/pump.rs"]
mod pump;

use first_gate::{rises, Recording};
pub use first_gate::{steps, Module, Step, RATE, TOLERANCE};
use pump::BLOCK;

/// Steps in the pattern.
pub const PATTERN: usize = 4;
/// Steps recorded after the one the change lands in or on.
pub const AFTER: usize = 10;

/// How the `bpm` write reaches the clock.
#[derive(Clone, Copy, Debug)]
pub enum Delivery {
    /// Offline: render up to the sample, then `RenderEngine::perform_control`.
    Offline,
    /// Live: a request timed `AtSample`.
    LiveAtSample,
    /// Live: a request timed to the clock's next bar line (4 beats a bar).
    LiveNextBar,
}

/// Where the write lands relative to the clock's steps.
#[derive(Clone, Copy, Debug)]
pub enum Landing {
    /// Exactly on the clock edge that starts step `step` (the bar line).
    OnEdge { step: usize },
    /// Three quarters of the way through step `step`, after its gate (half
    /// the step at most) has ended.
    MidStep { step: usize },
}

#[derive(Clone, Copy, Debug)]
pub struct Case {
    pub from_bpm: f64,
    pub to_bpm: f64,
    pub gate_length: f64,
    pub landing: Landing,
}

fn step_samples(bpm: f64) -> f64 {
    RATE as f64 * 60.0 / bpm
}

impl Case {
    /// The sample the write is timed for. A write on an edge lands on the
    /// clock's own rise: measured from a probe render of the same piece at
    /// the old tempo (the first beat is a sample short of the rest, so the
    /// edges are not at whole multiples of the step). A mid-step write is
    /// three quarters of the way through the step, moved down to the start
    /// of its block so it lands on the same sample offline and live.
    pub fn write_sample(&self, module: Module) -> u64 {
        match self.landing {
            Landing::OnEdge { step } => {
                let probe = Case {
                    to_bpm: self.from_bpm,
                    landing: Landing::OnEdge { step },
                    ..*self
                };
                let frames = ((step + 2) as f64 * step_samples(self.from_bpm)) as usize;
                let mut engine = offline::engine(&probe.document(module));
                let (clock, _) = offline::render(&mut engine, frames);
                let edges = rises(&clock);
                *edges
                    .get(step)
                    .unwrap_or_else(|| panic!("{self:?}: probe has only {} edges", edges.len()))
                    as u64
            }
            Landing::MidStep { step } => {
                let at = ((step as f64 + 0.75) * step_samples(self.from_bpm)).round() as u64;
                at / BLOCK as u64 * BLOCK as u64
            }
        }
    }

    /// How many samples a gate may be off: 2, and one more when a step is
    /// not a whole number of samples, where the integer gap between edges
    /// jitters by a sample on top of the sample the gate itself is short.
    pub fn slack(&self) -> i64 {
        let whole = |bpm: f64| (step_samples(bpm) - step_samples(bpm).round()).abs() < 1e-6;
        TOLERANCE + i64::from(!whole(self.from_bpm) || !whole(self.to_bpm))
    }

    /// The step the change is in or on.
    pub fn change_step(&self) -> usize {
        match self.landing {
            Landing::OnEdge { step } | Landing::MidStep { step } => step,
        }
    }

    fn document(&self, module: Module) -> Value {
        let steps: Vec<Value> = (0..PATTERN)
            .map(|i| json!({ "note": (i as i64) * 2 }))
            .collect();
        first_gate::document(module, (self.from_bpm, "beat"), self.gate_length, steps)
    }

    /// Frames to record: up to the change, then enough new-tempo steps.
    fn frames(&self, write_at: usize) -> usize {
        let before = write_at as f64 + step_samples(self.from_bpm);
        let frames = before + (AFTER + 2) as f64 * step_samples(self.to_bpm);
        (frames as usize).div_ceil(BLOCK) * BLOCK
    }
}

fn bpm_write(case: &Case, timing: ControlTiming) -> ControlWrite {
    ControlWrite {
        intent: ControlWriteIntent::Perform,
        timing,
        ..ControlWrite::new("clock", "bpm", ControlValue::Number(case.to_bpm as f32))
    }
}

pub fn record(case: &Case, module: Module, delivery: Delivery) -> Recording {
    let document = case.document(module);
    let write_at = case.write_sample(module) as usize;
    let frames = case.frames(write_at);
    match delivery {
        Delivery::Offline => {
            let mut engine = offline::engine(&document);
            let (mut clock, mut gate) = offline::render(&mut engine, write_at);
            offline::set(&engine, "clock", "bpm", case.to_bpm as f32);
            let (rest_clock, rest_gate) = offline::render(&mut engine, frames - write_at);
            clock.extend(rest_clock);
            gate.extend(rest_gate);
            Recording { clock, gate }
        }
        Delivery::LiveAtSample | Delivery::LiveNextBar => {
            let (running, pump) = pump::play(serde_json::from_value(document).unwrap());
            let when = match delivery {
                Delivery::LiveAtSample => ControlWhen::AtSample {
                    sample: write_at as u64,
                },
                _ => ControlWhen::NextBar {
                    beats_per_bar: Some(4.0),
                    clock: None,
                },
            };
            let write = bpm_write(
                case,
                ControlTiming {
                    when: Some(when),
                    ttl_ms: None,
                },
            );
            // A request timed to the next bar is made half a beat into the
            // bar before it (the clock starts on a bar line); the others
            // before any audio.
            let request_at = match delivery {
                Delivery::LiveNextBar => (4.5 * step_samples(case.from_bpm)) as usize,
                _ => 0,
            };
            let before = request_at.div_ceil(BLOCK);
            let (mut clock, mut gate) = pump.render(before);
            let acks = running.write_controls(&[write]);
            assert!(acks.error.is_none(), "{:?}", acks.error);
            let (rest_clock, rest_gate) = pump.render(frames / BLOCK - before);
            clock.extend(rest_clock);
            gate.extend(rest_gate);
            running.stop();
            Recording { clock, gate }
        }
    }
}
