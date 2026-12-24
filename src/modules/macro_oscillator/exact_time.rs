//! What the tests that pin exact time share: ten seconds at 48 kHz, the
//! step note 57 (A 220) takes, and the check on a phase.
//!
//! A phase stepped by a whole-number step is off from its rate times the
//! time only by the step's own rounding, which grows in a straight line:
//! so a phase within the bound after ten seconds is within sixty times it,
//! 1e-6 cycles or a five-thousandth of a sample at 220 Hz, after ten
//! minutes. `dsp::Phase`'s own tests run the ten minutes.

use super::engine::{EngineBlock, ENGINE_BLOCK};
use super::engines::testing::params;
use crate::dsp::Phase;

/// The sample rate the tests run at.
pub const RATE: f64 = 48_000.0;
/// Ten seconds at [`RATE`], in frames: a whole number of engine blocks.
pub const TEN_SECONDS: usize = 480_000;
/// The furthest a phase may be from its rate times the time, in cycles.
pub const BOUND: f64 = 1e-6 / 60.0;

/// Note 57 (A 220) as engines work it out, in cycles per sample.
pub fn note_57() -> f64 {
    params(57.0, false, true).note_to_cycles(57.0)
}

/// Runs `render` over `frames` frames, an engine block at a time.
pub fn run(frames: usize, mut render: impl FnMut(&mut EngineBlock)) {
    let mut block = [0.0; ENGINE_BLOCK];
    for _ in 0..frames / ENGINE_BLOCK {
        block.fill(0.0);
        render(&mut block);
    }
}

/// Asserts `phase` is within [`BOUND`] of `start` plus `cycles` per frame
/// over `frames` frames, around the cycle.
#[track_caller]
pub fn assert_on_time(what: &str, phase: Phase, start: f64, cycles: f64, frames: usize) {
    let exact = start + cycles * frames as f64;
    let off = (phase.cycles() - (exact - exact.floor())).abs();
    let off = off.min(1.0 - off);
    assert!(off < BOUND, "{what}: {off:e} cycles off");
}
