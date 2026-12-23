//! A sequencer driven sample by sample through its public `Module` API, for
//! clocks that change tempo or stop, resets and writes at exact moments.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use std::ops::Range;

use fugue::Module;

/// One step is 100 samples at 1 kHz.
pub const RATE: u32 = 1_000;
pub const D: usize = 100;
/// The clock and reset inputs stay high this long after each edge.
const PULSE: usize = 10;

/// What the sequencer put out after processing each sample.
#[derive(Default)]
pub struct Trace {
    pub gate: Vec<f32>,
    pub frequency: Vec<f32>,
    pub velocity: Vec<f32>,
}

/// Plays `seq` for `total` samples with clock rising edges on the samples
/// in `edges`.
pub fn drive(seq: &mut impl Module, edges: &[usize], total: usize) -> Trace {
    drive_with(seq, edges, None, total, |_, _| {})
}

/// As [`drive`], calling `event(sample, seq)` before each sample is
/// processed (to write a pattern, say) and raising `reset` at `reset_at`.
pub fn drive_with<M: Module>(
    seq: &mut M,
    edges: &[usize],
    reset_at: Option<usize>,
    total: usize,
    mut event: impl FnMut(usize, &mut M),
) -> Trace {
    let pulse = |t: usize, edge: usize| t >= edge && t < edge + PULSE;
    let mut trace = Trace::default();
    for t in 0..total {
        event(t, seq);
        let clock = edges.iter().any(|&e| pulse(t, e));
        seq.set_input("clock", f32::from(clock)).unwrap();
        if let Some(at) = reset_at {
            seq.set_input("reset", f32::from(pulse(t, at))).unwrap();
        }
        seq.process(1);
        trace.gate.push(seq.get_output("gate").unwrap());
        trace.frequency.push(seq.get_output("frequency").unwrap());
        trace.velocity.push(seq.get_output("velocity").unwrap());
    }
    trace
}

/// Edges every `D` from 0 through `last` inclusive.
pub fn steady(last: usize) -> Vec<usize> {
    (0..=last / D).map(|k| k * D).collect()
}

/// Asserts the gate is high (`high`) or low over every sample of `range`.
pub fn assert_level(gate: &[f32], range: Range<usize>, high: bool, what: &str) {
    if let Some(i) = range.clone().find(|&i| (gate[i] > 0.5) != high) {
        let level = if high { "high" } else { "low" };
        panic!("{what}: the gate should be {level} over {range:?} but is not at sample {i}");
    }
}
