//! Where the step and cell sequencers stand on their clock: which edges play
//! a step, what a reset leaves the next one to play, and whether one-shot
//! playback is over.

use std::sync::Arc;

use super::voice::StepVoice;
use crate::control_request::{ControlCells, ControlIndex, RtValue};
use crate::modules::ports::rises;

/// What a clock edge does to the step.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edge {
    /// Plays the current step: the first edge does, and the next one after
    /// a restart.
    Stay,
    /// Moves to the next step and plays it.
    Advance,
}

/// A sequencer's transport, which publishes the end of one-shot playback as
/// its `ended` control.
pub(crate) struct Transport {
    cells: Arc<ControlCells>,
    ended: ControlIndex,
    /// The next edge plays the current step rather than advancing past it.
    restart: bool,
    /// One-shot playback is over: clock edges play nothing until a restart,
    /// or a switch back to looping.
    finished: bool,
    last_clock: f32,
    last_reset: f32,
}

impl Transport {
    /// A transport at the start, publishing to the control `ended` of
    /// `cells`.
    pub fn new(cells: Arc<ControlCells>, ended: ControlIndex) -> Self {
        Self {
            cells,
            ended,
            restart: false,
            finished: false,
            last_clock: 0.0,
            last_reset: 0.0,
        }
    }

    /// Whether one-shot playback is over.
    #[inline]
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Takes a sample of the reset input. Returns whether it rose, which
    /// restarts playback.
    #[inline]
    pub fn reset(&mut self, reset: f32, voice: &mut StepVoice) -> bool {
        let rose = rises(reset, self.last_reset);
        self.last_reset = reset;
        if rose {
            self.restart(voice);
        }
        rose
    }

    /// Silences the voice and leaves the next clock edge to play the current
    /// step, also after one-shot playback is over.
    pub fn restart(&mut self, voice: &mut StepVoice) {
        voice.silence();
        self.restart = true;
        self.set_finished(false);
    }

    /// Ends one-shot playback, silencing the voice.
    pub fn finish(&mut self, voice: &mut StepVoice) {
        self.set_finished(true);
        voice.silence();
    }

    /// Takes a sample of the clock input, returning what an edge does.
    ///
    /// The voice times every edge, also those a finished sequencer plays
    /// nothing on, so the first step after a rest has the clock's length.
    #[inline]
    pub fn clock(&mut self, clock: f32, voice: &mut StepVoice) -> Option<Edge> {
        // Leaving one-shot playback once it is over plays on.
        if self.finished && !voice.one_shot {
            self.set_finished(false);
        }
        let rose = rises(clock, self.last_clock);
        self.last_clock = clock;
        if !rose {
            return None;
        }
        let first = !voice.clock_edge();
        if self.finished {
            return None;
        }
        let restarts = std::mem::take(&mut self.restart);
        Some(if first || restarts {
            Edge::Stay
        } else {
            Edge::Advance
        })
    }

    /// Publishing is a store, so it costs a clock edge nothing to speak of.
    fn set_finished(&mut self, finished: bool) {
        self.finished = finished;
        self.cells.publish(self.ended, RtValue::Bool(finished));
    }
}
