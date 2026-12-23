//! The schedule as the graph's request drain plays it in place, and how the
//! scheduler follows the steps the drain tells it.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicUsize, Ordering};

use super::*;

/// The next scheduler's [`BeatTable::id`]: never reused.
static NEXT_TABLE: AtomicUsize = AtomicUsize::new(1);

/// Who plays the schedule, and what the drain says of it (see [`BeatTable`]).
pub(super) struct Playing {
    /// Its id as a table.
    table: usize,
    /// The plan it plays: changed by every adoption but a retarget.
    pub(super) plan: u64,
    /// A [`Player`], as the drain last set it.
    player: AtomicU8,
    /// Who played the last block (see [`ControlScheduler::hand_over`]).
    last: Player,
    /// The step the drain last told, and whether it began on the sample it
    /// was told for.
    told_step: AtomicI64,
    told_began: AtomicBool,
}

impl Playing {
    pub(super) fn new() -> Self {
        Self {
            table: NEXT_TABLE.fetch_add(1, Ordering::Relaxed),
            plan: 0,
            player: AtomicU8::new(Player::Module as u8),
            last: Player::Module,
            told_step: AtomicI64::new(-1),
            told_began: AtomicBool::new(false),
        }
    }

    fn player(&self) -> Player {
        const CLOCK: u8 = Player::Clock as u8;
        const EDGES: u8 = Player::Edges as u8;
        match self.player.load(Ordering::Relaxed) {
            CLOCK => Player::Clock,
            EDGES => Player::Edges,
            _ => Player::Module,
        }
    }
}

impl ControlScheduler {
    /// Takes the schedule up, as a block starts, where whoever played the
    /// last one left it. Returns who plays this one.
    pub(super) fn hand_over(&mut self) -> Player {
        let player = self.playing.player();
        let last = std::mem::replace(&mut self.playing.last, player);
        if player == Player::Clock || last == Player::Clock {
            // The drain may have played a step since the last block.
            self.take_told();
        } else if last != player {
            // The other player played the entries up to this step, and
            // ramps in flight stop where they stand.
            self.skip_played();
            self.ramps.clear();
        }
        player
    }

    /// Outputs a block the drain plays on a clock: the step it told, constant
    /// through the block (the drain splits blocks on each step's sample).
    /// The gate and reset inputs are only followed, so playing on its own
    /// again sees no stale edge.
    pub(super) fn hold_told_step(&mut self, frames: usize) {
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
    fn told_gate(&self) -> f32 {
        if self.playing.told_began.load(Ordering::Relaxed) {
            return 1.0;
        }
        self.last_gate_in
    }

    /// Takes the step the drain last told, keeping the rest as playing on
    /// its own again needs it: the entries the drain played are skipped,
    /// its ramps are its own, and the next gate starts measuring the step
    /// length afresh.
    fn take_told(&mut self) {
        self.last_gate_in = self.told_gate();
        // A step tells of its own sample only: the drain tells none on the
        // segment it moves the schedule off its clock.
        self.playing.told_began.store(false, Ordering::Relaxed);
        self.current_step = self.playing.told_step.load(Ordering::Relaxed);
        self.skip_played();
        self.ramps.clear();
        self.first_gate_received = false;
        self.samples_since_gate = 0;
    }
}

impl BeatTable for ControlScheduler {
    fn id(&self) -> usize {
        self.playing.table
    }

    fn clock_input(&self) -> &str {
        "clock"
    }

    fn plan(&self) -> u64 {
        self.playing.plan
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn entry(&self, index: usize) -> Option<&TableEntry> {
        self.entries.get(index).map(|entry| &entry.entry)
    }

    fn set_played(&self, player: Player) {
        self.playing.player.store(player as u8, Ordering::Relaxed);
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
        if self.playing.last == Player::Clock {
            // As its next block takes it up (see `Self::take_told`).
            return Counted {
                step: self.playing.told_step.load(Ordering::Relaxed),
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
        self.playing.told_step.store(step, Ordering::Relaxed);
        self.playing.told_began.store(began, Ordering::Relaxed);
    }
}
