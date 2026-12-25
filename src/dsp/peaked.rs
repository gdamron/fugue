//! How far a ringing tail has fallen: what a module that rings down measures
//! for the [`Tail`](crate::Tail) it describes to its holder.

/// The shortest a tail stays quiet before it retires, in seconds.
const HOLD_SECONDS: f32 = 0.05;

/// The fewest frames a tail stays quiet before it retires (see
/// [`Tail::hold`](crate::Tail::hold)), at `sample_rate`.
pub(crate) fn shortest_hold(sample_rate: f32) -> u64 {
    (sample_rate * HOLD_SECONDS).ceil() as u64
}

/// How loud something was in the last block, against its own peak since it
/// was made. A module makes a fresh one as it falls silent, so each tail is
/// measured against its own loudest.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Peaked {
    last: f32,
    peak: f32,
}

impl Peaked {
    /// A block starts.
    #[inline]
    pub fn begin(&mut self) {
        self.last = 0.0;
    }

    /// It was as loud as `loudness` (0 or more) in this block. Runs up to
    /// once a sample.
    #[inline(always)]
    pub fn note(&mut self, loudness: f32) {
        self.last = self.last.max(loudness);
        self.peak = self.peak.max(loudness);
    }

    /// Whether it has been anything but silent.
    pub fn sounded(&self) -> bool {
        self.peak > 0.0
    }

    /// The loudest it has been.
    pub fn peak(&self) -> f32 {
        self.peak
    }

    /// The loudest it was in the last block, as a fraction of its peak; 0
    /// if it has not sounded.
    pub fn fraction(&self) -> f32 {
        match self.sounded() {
            true => self.last / self.peak,
            false => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_is_measured_against_its_own_peak() {
        let mut tail = Peaked::default();
        assert!(!tail.sounded());
        assert_eq!(tail.fraction(), 0.0);
        tail.note(0.5);
        tail.note(0.25);
        assert_eq!((tail.fraction(), tail.peak()), (1.0, 0.5));
        tail.begin();
        assert_eq!(tail.fraction(), 0.0, "nothing yet in this block");
        tail.note(0.125);
        assert_eq!((tail.fraction(), tail.peak()), (0.25, 0.5));
    }
}
