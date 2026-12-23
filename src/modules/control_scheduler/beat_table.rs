//! The schedule as the graph's request drain plays it in place, and how the
//! scheduler follows the steps the drain tells it.

use super::*;

impl ControlScheduler {
    pub(super) fn player(&self) -> Player {
        match self.player.load(Ordering::Relaxed) {
            1 => Player::Clock,
            2 => Player::Edges,
            _ => Player::Module,
        }
    }

    /// A block the drain plays the schedule in: the step is the one the
    /// drain told, constant through the block (the drain splits blocks on
    /// each step's sample). The gate and reset inputs are only followed,
    /// so playing on its own again sees no stale edge.
    pub(super) fn follow_drain(&mut self, frames: usize) {
        self.take_told();
        for i in 0..frames {
            self.outputs.set(i, [self.current_step as f32]);
        }
        if let Some(last) = frames.checked_sub(1) {
            self.last_gate_in = self.inputs.at(CLOCK_IN, last);
            self.last_reset_in = self.inputs.at(RESET_IN, last);
        }
    }

    /// The clock input's last level as the drain counted it: a step told
    /// as beginning on this block's first sample (the drain splits blocks
    /// on each step's sample) has its gate counted already, and a rise of
    /// the input there is not another, whichever step it is (a clock reset
    /// on that beat tells step 0 again).
    pub(super) fn told_gate(&self) -> f32 {
        if self.told_began.load(Ordering::Relaxed) {
            return 1.0;
        }
        self.last_gate_in
    }

    /// Takes the step the drain last told, keeping the rest as playing on
    /// its own again needs it: the entries the drain played are skipped,
    /// its ramps are its own, and the next gate starts measuring the step
    /// length afresh.
    pub(super) fn take_told(&mut self) {
        self.last_gate_in = self.told_gate();
        // A step tells of its own sample only: the drain tells none on the
        // segment it moves the schedule off its clock.
        self.told_began.store(false, Ordering::Relaxed);
        self.current_step = self.told_step.load(Ordering::Relaxed);
        self.skip_played();
        self.ramps.clear();
        self.first_gate_received = false;
        self.samples_since_gate = 0;
    }
}

impl BeatTable for ControlScheduler {
    fn id(&self) -> usize {
        self.table
    }

    fn clock_input(&self) -> &str {
        "clock"
    }

    fn plan(&self) -> u64 {
        self.plan
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn entry(&self, index: usize) -> Option<&TableEntry> {
        self.entries.get(index).map(|entry| &entry.entry)
    }

    fn set_played(&self, player: Player) {
        self.player.store(player as u8, Ordering::Relaxed);
    }

    fn reset_input(&self) -> Option<&str> {
        Some("reset")
    }

    fn held_input(&self, port: usize) -> f32 {
        match port {
            CLOCK_IN => self.inputs.at(CLOCK_IN, 0),
            RESET_IN => self.inputs.at(RESET_IN, 0),
            _ => 0.0,
        }
    }

    fn counted(&self) -> Counted {
        if self.followed == Player::Clock {
            // As its next block takes it up (see `Self::take_told`).
            return Counted {
                step: self.told_step.load(Ordering::Relaxed),
                gate: self.told_gate(),
                reset: self.last_reset_in,
                since: 0,
                interval: self.step_duration_samples,
                measured: false,
            };
        }
        Counted {
            step: self.current_step,
            gate: self.last_gate_in,
            reset: self.last_reset_in,
            since: self.samples_since_gate,
            interval: self.step_duration_samples,
            measured: self.first_gate_received,
        }
    }

    fn target_module(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(|entry| entry.module.as_str())
    }

    fn set_step(&self, step: i64, began: bool) {
        self.told_step.store(step, Ordering::Relaxed);
        self.told_began.store(began, Ordering::Relaxed);
    }
}
