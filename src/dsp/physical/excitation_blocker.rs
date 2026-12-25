//! The DC blocker between an excitation and the string it strikes.

use crate::dsp::DcBlocker;

/// The corner of a blocker that follows the pitch, as a fraction of it: two
/// octaves under.
const CORNER_PER_PITCH: f32 = 0.25;

/// Takes the average out of what strikes a string, which the string would
/// hold as an offset that rings as long as the note.
///
/// A pluck is no longer than a period, and on a high note a blocker at 10 or
/// 20 Hz takes dozens of periods to take its average back out, heard as a
/// thump. With the corner two octaves under the pitch it is gone in a few
/// periods, and the fundamental loses a quarter of a decibel.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ExcitationBlocker {
    blocker: DcBlocker,
    sample_rate: f32,
    /// The lowest the corner goes, and where it is now, in hertz.
    floor_hz: f32,
    corner_hz: f32,
}

impl ExcitationBlocker {
    /// A blocker with its corner at `floor_hz`, the lowest it goes.
    pub fn new(sample_rate: u32, floor_hz: f32) -> Self {
        Self {
            blocker: DcBlocker::with_cutoff(sample_rate, floor_hz),
            sample_rate: sample_rate.max(1) as f32,
            floor_hz,
            corner_hz: floor_hz,
        }
    }

    /// Puts the corner two octaves under `pitch`, a fraction of the sample
    /// rate, or at the floor if that is higher; a pitch of 0 asks for the
    /// floor. The pole is worked out only as the corner moves.
    /// Runs at most once a block.
    #[inline]
    pub fn follow(&mut self, pitch: f32) {
        let corner = (CORNER_PER_PITCH * pitch * self.sample_rate).max(self.floor_hz);
        if corner != self.corner_hz {
            self.corner_hz = corner;
            self.blocker.set_cutoff(self.sample_rate as u32, corner);
        }
    }

    /// Filters one sample. Runs every sample.
    #[inline]
    pub fn process(&mut self, input: f32) -> f32 {
        self.blocker.process(input)
    }

    /// Whether it holds nothing: fed zeros, it plays zeros.
    pub fn is_silent(&self) -> bool {
        self.blocker.is_silent()
    }

    /// Clears what it holds; the corner stays.
    pub fn reset(&mut self) {
        self.blocker.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const FLOOR_HZ: f32 = 20.0;

    /// The corner is a quarter of the pitch, never under the floor, and
    /// comes back to it.
    #[test]
    fn the_corner_follows_the_pitch_down_to_its_floor() {
        for (hz, corner) in [(2_000.0, 500.0), (40.0, FLOOR_HZ), (0.0, FLOOR_HZ)] {
            let mut blocker = ExcitationBlocker::new(RATE, FLOOR_HZ);
            blocker.follow(4_000.0 / RATE as f32);
            blocker.follow(hz / RATE as f32);
            let mut fixed = DcBlocker::with_cutoff(RATE, corner);
            for n in 0..200 {
                let x = if n < 20 { 1.0 } else { 0.0 };
                let (followed, expected) = (blocker.process(x), fixed.process(x));
                assert!((followed - expected).abs() < 1e-6, "{hz} Hz, sample {n}");
            }
        }
    }
}
