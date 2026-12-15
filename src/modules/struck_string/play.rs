//! Playing frame by frame, whole or split around the bridge.
//!
//! Each frame strikes on a rising gate, moves the damper, plays the strings
//! and sends their reflections from the bridge back toward the hammer.
//! Only that reflection needs the `bridge` input, and it reaches the hammer
//! (and from there the outputs) no sooner than the shortest return line,
//! `back` frames later. So a loop patched from the outputs back to `bridge`
//! can run that many frames at a time (see [`crate::FeedbackCut`]):
//! [`StruckString::emit_frames`] plays them, the loop's other modules run,
//! then [`StruckString::absorb_frames`] adds what arrived at the bridge to
//! the reflections those frames sent. [`StruckString::run`] does the same
//! in pieces of at most `back` frames, so either way the output is the same
//! bit for bit, and the same at any block size.

use super::live::TICK;
use super::quiet::SILENT;
use super::{StruckString, BRIDGE_IN, GATE_IN, IMPACT, OUTPUT};
use crate::dsp::declick_gain;

/// The largest the bridge input may move the bridge, in the units of
/// `audio`.
const BRIDGE_BOUND: f32 = 16.0;

impl StruckString {
    /// Plays and takes in `frames` frames.
    pub(super) fn run(&mut self, frames: usize) {
        let mut start = 0;
        while start < frames {
            let end = (start + self.back).min(frames);
            self.emit_frames(start, end);
            self.absorb_frames(start, end);
            start = end;
        }
    }

    /// Plays frames `start..end` without the `bridge` input.
    pub(super) fn emit_frames(&mut self, start: usize, end: usize) {
        self.quiet.base = self.quiet.now - start as u64;
        for i in start..end {
            if self.tick == 0 {
                self.follow_frequency(i);
                self.refresh();
            }
            self.tick += 1;
            if self.tick == TICK {
                self.tick = 0;
            }
            let gate = self.inputs[GATE_IN][i];
            let high = gate > 0.0;
            if high && !self.gate_high {
                self.strike(i);
                self.quiet.struck();
                self.ringing.fed = true;
            }
            self.gate_high = high;
            let damper = self.step_damper();
            let (sound, force) = self.strings.frame(&self.losses, damper, i);
            let sent = self.strings.take_written();
            self.ringing.sent(sent);
            self.quiet.played(sent, self.back);
            let flying = self.strings.hammer_flying();
            if !flying && self.quiet.fallen(self.strings.pass(), self.back) {
                // Far under hearing: silence, exactly.
                self.strings.silence_at(i);
                self.quiet.hush();
            }
            self.quiet.mark();
            self.quiet.now += 1;
            // The strings' average, so a note is as loud whatever their
            // number.
            let mut sound = sound * self.share;
            if self.takeover_left > 0.0 {
                sound += self.takeover * declick_gain(self.takeover_left);
                self.takeover_left = (self.takeover_left - self.takeover_step()).max(0.0);
            }
            self.last_sound = sound;
            // What the strike pushes and what the bridge brings in hold the
            // strings off centre for a while: none of it is heard.
            let mut sound = self.out_blocker.process(sound);
            if self.quiet.silenced && sound.abs() < SILENT {
                // The strings are silent and what the blocker still lets
                // out has died away under them: nothing, exactly.
                self.out_blocker.reset();
                sound = 0.0;
            }
            let level = self.level.next_value();
            self.audio[i] = (sound * OUTPUT * level).clamp(-1.0, 1.0);
            self.impact[i] = (force * IMPACT * level).min(1.0);
        }
        self.heard |= end > start;
    }

    /// Takes in the `bridge` input over frames `start..end`, played by
    /// [`Self::emit_frames`]: what arrived moves the bridge in the
    /// reflections those frames sent.
    pub(super) fn absorb_frames(&mut self, start: usize, end: usize) {
        for i in start..end {
            let x = self.inputs[BRIDGE_IN][i];
            let x = if self.connected[BRIDGE_IN] && x.is_finite() {
                x.clamp(-BRIDGE_BOUND, BRIDGE_BOUND)
            } else {
                0.0
            };
            // A steady push would build up in the strings without end.
            let moved = self.bridge_blocker.process(x) / OUTPUT;
            // Silent strings stay silent under motion that would not reach
            // SILENT: what the blocker lets out as it dies away, a loop's
            // last whisper.
            let faint = self.quiet.hushed_at(i) && moved.abs() < SILENT;
            if moved != 0.0 && !faint {
                self.quiet.took_in(i, moved);
                self.strings.move_bridge(moved, i);
                self.ringing.fed = true;
            }
        }
    }
}
