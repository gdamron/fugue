//! What an LFO says so the development instance holding it can rest (see
//! `crate::traits::rest`): it keeps time in a whole-number phase, so while
//! its rate, its tempo and its sync hold it moves on by any number of
//! frames exactly.

use super::{Lfo, BPM_IN, RATE_MOD_IN, SYNC_IN};
use crate::dsp::PhaseStep;
use crate::modules::note_division;
use crate::traits::rest::{Ports, Skip};

/// `sync`, `rate_mod` and `bpm`, by bit.
const SYNC: Ports = 1 << SYNC_IN;
const RATE_MOD: Ports = 1 << RATE_MOD_IN;
const BPM: Ports = 1 << BPM_IN;

impl Lfo {
    /// Exact while its sync, its rate modulation (when it has any depth)
    /// and its tempo hold, and not while its phase offset glides.
    pub(super) fn rest_skip(&self) -> Skip {
        if !self.started || self.offset.is_gliding() {
            return Skip::Never;
        }
        let rate_mod = if self.rate_mod_depth == 0.0 {
            0
        } else {
            RATE_MOD
        };
        Skip::Exact(SYNC | rate_mod | BPM)
    }

    /// Moves the phase on by `frames` steps of the rate its last frame
    /// played, in one step: at the tempo that frame carried, which held
    /// while it rested, though the block read its tempo at its first.
    pub(super) fn rest_advance(&mut self, frames: u64) {
        let tempo = note_division::tempo(self.inputs.patched(BPM_IN, self.last_frame), self.bpm);
        self.synced = note_division::division_seconds(self.division, tempo).map(|s| 1.0 / s);
        let step =
            PhaseStep::per_sample(self.rate_at(self.last_frame), f64::from(self.sample_rate));
        self.exact.advance(step.times(frames));
        self.phase = self.exact.to_f32();
    }

    /// What its bipolar output (0) and unipolar output (1) can carry.
    pub(super) fn rest_output_bounds(output: usize) -> Option<(f32, f32)> {
        match output {
            0 => Some((-1.0, 1.0)),
            1 => Some((0.0, 1.0)),
            _ => None,
        }
    }
}
