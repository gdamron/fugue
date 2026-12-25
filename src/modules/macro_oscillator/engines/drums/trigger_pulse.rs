//! The trigger circuit of the analog drums (see [`super::analog_bass`] and
//! [`super::analog_snare`], whose reference files it is ported from).

use super::super::filters::Rate;
use crate::dsp::flush;

/// The pulse a strike sends into an analog drum: 1 ms high, its last sample
/// one lower, then an exponential fall.
pub(super) struct TriggerPulse {
    /// How long it stays high, in samples.
    width: usize,
    /// How much of itself it keeps each sample as it falls.
    decay: f32,
    remaining: usize,
    height: f32,
    value: f32,
}

impl TriggerPulse {
    /// A pulse that falls with a time constant of `fall` seconds.
    pub fn new(rate: Rate, fall: f32) -> Self {
        Self {
            width: rate.samples(1.0e-3),
            decay: 1.0 - rate.per_second(fall),
            remaining: 0,
            height: 0.0,
            value: 0.0,
        }
    }

    /// Starts the pulse over, higher the harder the `accent` (0 to 1).
    /// Runs once a strike.
    #[inline]
    pub fn strike(&mut self, accent: f32) {
        self.remaining = self.width;
        self.height = 3.0 + 7.0 * accent;
    }

    /// The pulse's next sample. Runs every sample, so it is always inlined,
    /// and `value` is stored in each branch: stored once after them, it cost
    /// the snare's sample loop eleven more instructions.
    #[inline(always)]
    pub fn next(&mut self) -> f32 {
        if self.remaining == 0 {
            self.value = flush(self.value * self.decay);
        } else {
            self.remaining -= 1;
            self.value = match self.remaining {
                0 => self.height - 1.0,
                _ => self.height,
            };
        }
        self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strike_holds_a_millisecond_steps_down_and_falls_to_silence() {
        let mut pulse = TriggerPulse::new(Rate::new(48_000), 0.2e-3);
        assert_eq!(pulse.next(), 0.0, "silent before a strike");
        pulse.strike(1.0);
        for _ in 0..47 {
            assert_eq!(pulse.next(), 10.0);
        }
        assert_eq!(pulse.next(), 9.0);
        let mut last = 9.0;
        for _ in 0..10 {
            let next = pulse.next();
            assert!(next > 0.0 && next < last, "{next} after {last}");
            last = next;
        }
        (0..48_000).for_each(|_| _ = pulse.next());
        assert_eq!(pulse.next(), 0.0);
    }
}
