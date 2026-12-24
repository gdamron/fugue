//! The delay frame by frame, whole or split around its line's writes.
//!
//! Each frame reads the line, advances the glides and the hold loop, and
//! asks the line to record its input plus the feedback. Only that write
//! needs the input, and what a frame reads is at least the shortest time
//! back, so a loop patched around the delay can run a chunk that long at a
//! time (see [`crate::FeedbackCut`]): [`Delay::emit_frames`] plays the chunk and
//! keeps its writes, the loop's other modules run, then
//! [`Delay::absorb_frames`] records them with the input they made. Both run the
//! same frames as [`Delay::run`] and read the same samples, so either
//! way the output is the same bit for bit.
//!
//! Each runs in one of two forms, chosen once a call: the plain one, and,
//! while a line emptied by a retire refills, the `EMPTIED` one (see
//! [`crate::dsp::DelayLine`]).

use super::{soft_clip, Delay, AUDIO_IN, TIME_MOD_IN};

/// A frame's write to the line: the input is added to `fed` (the feedback
/// share of what the frame read), clipped, and recorded at `level`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Write {
    fed: f32,
    level: f32,
}

impl Write {
    /// What the line records for `input`.
    #[inline]
    fn of(self, input: f32) -> f32 {
        let input = if input.is_finite() { input } else { 0.0 };
        soft_clip(input + self.fed) * self.level
    }
}

impl Delay {
    /// Prepares a run of frames: the time the controls and tempo ask for
    /// now, and, before the first frame is played, no glide to it.
    fn start(&mut self, frames: usize) {
        self.begin_ringing();
        if frames > 0 {
            self.last_frame = frames - 1;
        }
        self.heads.retarget(self.time_samples());
        if !self.heard && frames > 0 {
            // The first frame plays where the controls and tempo are now.
            self.heads.settle();
            self.feedback.settle();
            self.heard = true;
        }
    }

    /// Frame `i`'s reads, `behind` writes before the line has them: what
    /// the delay plays before hold, and the write it asks for.
    #[inline]
    fn frame<const EMPTIED: bool>(
        &mut self,
        i: usize,
        modulation: f32,
        behind: usize,
    ) -> (f32, Option<Write>) {
        let reads = self.heads.next();
        let shift = self.inputs.at(TIME_MOD_IN, i) * modulation;
        let shift = if shift.is_finite() { shift } else { 0.0 };
        let mut live = self.read::<EMPTIED>(reads.from, shift, behind);
        if reads.weight > 0.0 {
            let incoming = self.read::<EMPTIED>(reads.to, shift, behind);
            live += reads.weight * (incoming - live);
        }
        let feedback = self.feedback.next_value();
        let write = self.hold.recording().then(|| {
            let level = self.hold.write_level();
            self.hold.recorded();
            Write {
                fed: feedback * live,
                level,
            }
        });
        (live, write)
    }

    /// Plays and records `frames` frames.
    pub(super) fn run(&mut self, frames: usize) {
        match self.line.is_whole() {
            true => self.run_as::<false>(frames),
            false => self.run_as::<true>(frames),
        }
    }

    fn run_as<const EMPTIED: bool>(&mut self, frames: usize) {
        self.start(frames);
        let modulation = self.time_mod_depth * self.sample_rate as f32;
        let mut writes = 0;
        for i in 0..frames {
            let (live, write) = self.frame::<EMPTIED>(i, modulation, 0);
            if let Some(write) = write {
                self.line
                    .write_as::<EMPTIED>(write.of(self.inputs.at(AUDIO_IN, i)));
                writes += 1;
            }
            let heard = self.hold.next::<EMPTIED>(live, &self.line, 0);
            self.outputs.set(i, [heard]);
        }
        self.wrote(writes);
        self.ringing.fed_by(&self.inputs.block(AUDIO_IN)[..frames]);
        self.ringing.played(&self.outputs.block(0)[..frames]);
    }

    /// Plays `frames` frames (at most the shortest time) without the
    /// `audio` input, keeping their writes for [`Self::absorb_frames`].
    pub(super) fn emit_frames(&mut self, frames: usize) {
        match self.line.is_whole() {
            true => self.emit_as::<false>(frames),
            false => self.emit_as::<true>(frames),
        }
    }

    fn emit_as<const EMPTIED: bool>(&mut self, frames: usize) {
        let frames = frames.min(self.shortest).min(self.writes.len());
        self.start(frames);
        let modulation = self.time_mod_depth * self.sample_rate as f32;
        let mut behind = 0;
        for i in 0..frames {
            let (live, write) = self.frame::<EMPTIED>(i, modulation, behind);
            behind += usize::from(write.is_some());
            self.writes[i] = write;
            let heard = self.hold.next::<EMPTIED>(live, &self.line, behind);
            self.outputs.set(i, [heard]);
        }
        self.ringing.played(&self.outputs.block(0)[..frames]);
        self.emitted = frames;
    }

    /// Records the writes [`Self::emit_frames`] kept, with the `audio`
    /// input of the same frames.
    pub(super) fn absorb_frames(&mut self, frames: usize) {
        match self.line.is_whole() {
            true => self.absorb_as::<false>(frames),
            false => self.absorb_as::<true>(frames),
        }
    }

    fn absorb_as<const EMPTIED: bool>(&mut self, frames: usize) {
        let frames = frames.min(self.emitted);
        let mut writes = 0;
        for i in 0..frames {
            if let Some(write) = self.writes[i] {
                self.line
                    .write_as::<EMPTIED>(write.of(self.inputs.at(AUDIO_IN, i)));
                writes += 1;
            }
        }
        self.wrote(writes);
        self.ringing.fed_by(&self.inputs.block(AUDIO_IN)[..frames]);
        self.emitted = 0;
    }
}
