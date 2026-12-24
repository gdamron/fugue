//! Pre-allocated circular delay buffer.

/// Circular delay buffer with indexed read. Pre-allocated at construction.
///
/// Supports reading at whole or fractional offsets into the past and
/// writing at the current head position. All operations are O(1) with no
/// allocation, except [`DelayLine::clear`], which sets every sample;
/// [`DelayLine::clear_lazily`] empties a line in O(1) whatever its length.
///
/// A lazily emptied line is read and written through the `EMPTIED` forms
/// ([`DelayLine::read_as`], [`DelayLine::read_fractional_within_as`],
/// [`DelayLine::write_as`]) until it is whole again
/// ([`DelayLine::is_whole`]): they mask what it held before and count what
/// it took since. The plain forms cost nothing for that, so a module picks
/// the form once a block, and pays only while its line refills.
pub struct DelayLine {
    buffer: Vec<f32>,
    index: usize,
    /// How many of the newest samples hold what was written since the line
    /// was last emptied lazily, up to its length: older samples read 0. A
    /// new line holds silence, so it starts whole.
    filled: usize,
}

impl DelayLine {
    /// Creates a new delay line with the given length (in samples).
    pub fn new(length: usize) -> Self {
        let length = length.max(1);
        Self {
            buffer: vec![0.0; length],
            index: 0,
            filled: length,
        }
    }

    /// Reads from the delay line at `offset` samples in the past, where
    /// `offset` is at most the buffer length. The line must be whole.
    #[inline]
    pub fn read(&self, offset: usize) -> f32 {
        self.read_as::<false>(offset)
    }

    /// [`DelayLine::read`] of a line that may be lazily emptied when
    /// `EMPTIED`: it reads 0 further back than it was written since. With
    /// `EMPTIED` false the line must be whole, and the read costs nothing
    /// more than a plain one.
    #[inline]
    pub fn read_as<const EMPTIED: bool>(&self, offset: usize) -> f32 {
        let len = self.buffer.len();
        debug_assert!(offset <= len, "delay offset {offset} exceeds length {len}");
        debug_assert!(EMPTIED || self.is_whole(), "an emptied line read as whole");
        // With `offset` clamped to `len`, `index + len - offset` lies in
        // `[0, 2 * len)`, so one conditional subtract wraps it without an
        // integer divide per read.
        let offset = offset.min(len);
        // Offset 0 is the oldest sample, the same as `len`.
        if EMPTIED && self.filled < len && (offset == 0 || offset > self.filled) {
            return 0.0;
        }
        let pos = self.index + len - offset;
        let pos = if pos >= len { pos - len } else { pos };
        self.buffer[pos]
    }

    /// Empties the line: every sample it holds reads 0. Sets each sample,
    /// so it takes time in proportion to the line's length. Never
    /// allocates.
    pub fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.filled = self.buffer.len();
    }

    /// Empties the line without touching a sample, in the same time however
    /// long it is: a minute-long line is emptied on the audio thread as
    /// cheaply as a short one. Until it is whole again it must be read and
    /// written through the `EMPTIED` forms, which read it exactly as if
    /// [`DelayLine::clear`] had set each sample to 0. Never allocates.
    pub fn clear_lazily(&mut self) {
        self.filled = 0;
    }

    /// Whether the line holds no sample from before it was last emptied
    /// lazily, so its plain forms read it.
    #[inline]
    pub fn is_whole(&self) -> bool {
        self.filled == self.buffer.len()
    }

    /// The number of samples the line holds: the longest offset it reads.
    #[inline]
    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    /// Whether the line holds no samples. Never true: a line holds at least
    /// one.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    /// Reads between samples: `offset` samples in the past, where `offset`
    /// may fall between two whole samples. A whole offset reads that sample
    /// exactly, bit for bit, as [`DelayLine::read`] does. Between samples it
    /// interpolates with a four-point cubic (Catmull-Rom) through the
    /// samples either side, so a read head that moves smoothly (chorus,
    /// tape wow) neither steps nor dulls the highs the way a straight line
    /// between two samples does. Offsets below 2 interpolate linearly, as
    /// the newer neighbour a cubic needs has not been written yet.
    ///
    /// `offset` is clamped to `[1, len - 2]`, the span every neighbour
    /// read stays inside.
    // Up to three times a sample for each string: one copy, for the nearest
    // offset it fixes.
    #[inline(never)]
    pub fn read_fractional(&self, offset: f32) -> f32 {
        self.read_fractional_within(offset, 1, 0)
    }

    /// [`DelayLine::read_fractional`] for a reader that may not see the
    /// `nearest - 1` newest samples, and that `behind` writes it has yet to
    /// make: `offset` counts back from the newest sample as it will be once
    /// they are made (clamped to `[nearest, len - 2]`), and an offset
    /// within one sample of `nearest` interpolates linearly, as the newer
    /// neighbour a cubic needs may not be written yet. The same offset and
    /// `nearest` read the same samples, bit for bit, whatever `behind` is,
    /// so long as `behind < nearest`. `read_fractional` is `nearest` 1 and
    /// `behind` 0.
    #[inline(always)]
    pub fn read_fractional_within(&self, offset: f32, nearest: usize, behind: usize) -> f32 {
        self.read_fractional_within_as::<false>(offset, nearest, behind)
    }

    /// [`DelayLine::read_fractional_within`] of a line that may be lazily
    /// emptied when `EMPTIED` (see [`DelayLine::read_as`]).
    // Once or twice a sample in a delay, as part of the read that calls it.
    #[inline(always)]
    pub fn read_fractional_within_as<const EMPTIED: bool>(
        &self,
        offset: f32,
        nearest: usize,
        behind: usize,
    ) -> f32 {
        let longest = self.buffer.len().saturating_sub(2).max(1) as f32;
        let nearest_offset = (nearest.max(1) as f32).min(longest);
        let offset = if offset.is_finite() {
            offset.clamp(nearest_offset, longest)
        } else {
            nearest_offset
        };
        let whole = offset.floor();
        let t = offset - whole;
        let i = whole as usize;
        if t == 0.0 {
            return self.read_as::<EMPTIED>(i - behind);
        }
        // `i + 1` is older than `i`: the read moves back in time as `t`
        // grows.
        let (near, far) = (
            self.read_as::<EMPTIED>(i - behind),
            self.read_as::<EMPTIED>(i + 1 - behind),
        );
        if i <= nearest {
            return near + t * (far - near);
        }
        let newer = self.read_as::<EMPTIED>(i - 1 - behind);
        let older = self.read_as::<EMPTIED>(i + 2 - behind);
        let c1 = 0.5 * (far - newer);
        let c2 = newer - 2.5 * near + 2.0 * far - 0.5 * older;
        let c3 = 0.5 * (older - newer) + 1.5 * (near - far);
        ((c3 * t + c2) * t + c1) * t + near
    }

    /// The `count` newest samples, oldest first, as the two runs of the
    /// buffer they lie in (the second empty unless they wrap). `count` is
    /// at most the line's length and, in an emptied line, the samples
    /// written since.
    pub fn newest(&self, count: usize) -> (&[f32], &[f32]) {
        let count = count.min(self.buffer.len());
        match self.index.checked_sub(count) {
            Some(start) => (&self.buffer[start..self.index], &[]),
            None => {
                let wrapped = self.buffer.len() - (count - self.index);
                (&self.buffer[wrapped..], &self.buffer[..self.index])
            }
        }
    }

    /// Writes a value at the current position and advances the write head.
    /// The line must be whole.
    #[inline]
    pub fn write_and_advance(&mut self, value: f32) {
        self.write_as::<false>(value);
    }

    /// [`DelayLine::write_and_advance`] into a line that may be lazily
    /// emptied when `EMPTIED`: it counts the write towards the line being
    /// whole again. With `EMPTIED` false the line must be whole.
    #[inline]
    pub fn write_as<const EMPTIED: bool>(&mut self, value: f32) {
        debug_assert!(
            EMPTIED || self.is_whole(),
            "an emptied line written as whole"
        );
        self.buffer[self.index] = value;
        self.index += 1;
        if self.index >= self.buffer.len() {
            self.index = 0;
        }
        if EMPTIED && self.filled < self.buffer.len() {
            self.filled += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_matches_modulo_wrap_for_every_offset_and_head() {
        let len = 7;
        let mut line = DelayLine::new(len);
        for step in 0..3 * len {
            for offset in 0..=len {
                let expected = line.buffer[(line.index + len - offset) % len];
                assert_eq!(line.read(offset), expected, "step {step} offset {offset}");
            }
            line.write_and_advance(step as f32);
        }
    }

    fn line_of(values: &[f32], len: usize) -> DelayLine {
        let mut line = DelayLine::new(len);
        for &value in values {
            line.write_and_advance(value);
        }
        line
    }

    #[test]
    fn a_whole_fractional_offset_reads_that_sample_bit_for_bit() {
        let values: Vec<f32> = (0..32).map(|n| (n as f32 * 0.37).sin()).collect();
        let line = line_of(&values, 32);
        for offset in 1..=30 {
            assert_eq!(
                line.read_fractional(offset as f32).to_bits(),
                line.read(offset).to_bits(),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn between_samples_a_ramp_reads_on_the_line_through_them() {
        // A cubic through four points of a straight line is that line, so
        // a ramp shows where the read lands.
        let values: Vec<f32> = (0..16).map(|n| n as f32).collect();
        let line = line_of(&values, 16);
        // The newest sample (15.0) is at offset 1; offset 3.25 is a quarter
        // of the way from offset 3 (13.0) to offset 4 (12.0).
        assert!((line.read_fractional(3.25) - 12.75).abs() < 1e-5);
        assert!((line.read_fractional(1.5) - 14.5).abs() < 1e-5);
        assert!((line.read_fractional(7.9) - 8.1).abs() < 1e-4);
    }

    #[test]
    fn a_fractional_read_is_continuous_as_the_offset_sweeps() {
        let values: Vec<f32> = (0..256).map(|n| (n as f32 * 0.21).sin()).collect();
        let line = line_of(&values, 256);
        let mut last = line.read_fractional(1.0);
        let mut offset = 1.0f32;
        while offset < 200.0 {
            offset += 0.01;
            let now = line.read_fractional(offset);
            // The signal moves at most 0.21 per sample, so 0.01 of a
            // sample moves it at most about 0.0021 (cubic overshoot aside).
            assert!(
                (now - last).abs() < 0.004,
                "offset {offset}: {last} -> {now}"
            );
            last = now;
        }
    }

    #[test]
    fn a_fractional_offset_outside_the_line_is_clamped_into_it() {
        let values: Vec<f32> = (0..8).map(|n| n as f32).collect();
        let line = line_of(&values, 8);
        assert_eq!(line.read_fractional(0.0), line.read(1));
        assert_eq!(line.read_fractional(f32::NAN), line.read(1));
        assert_eq!(line.read_fractional(100.0), line.read(6));
    }

    #[test]
    fn an_emptied_line_reads_as_one_set_to_zero_without_touching_a_sample() {
        let len = 7;
        let values: Vec<f32> = (1..=len + 3).map(|n| n as f32).collect();
        let mut line = line_of(&values, len);
        let held = line.buffer.clone();
        line.clear_lazily();
        assert_eq!(line.buffer, held, "emptying zeroes no sample");
        let mut zeroed = line_of(&values, len);
        zeroed.clear();
        for step in 0..2 * len {
            assert_eq!(line.is_whole(), step >= len, "step {step}");
            for offset in 0..=len {
                assert_eq!(
                    line.read_as::<true>(offset).to_bits(),
                    zeroed.read(offset).to_bits(),
                    "step {step} offset {offset}"
                );
            }
            for offset in [1.0, 1.5, 2.25, 3.0, 4.75] {
                assert_eq!(
                    line.read_fractional_within_as::<true>(offset, 1, 0)
                        .to_bits(),
                    zeroed.read_fractional(offset).to_bits(),
                    "step {step} offset {offset}"
                );
            }
            let value = -(step as f32) - 0.5;
            line.write_as::<true>(value);
            zeroed.write_and_advance(value);
        }
    }

    #[test]
    fn a_cleared_line_holds_zeros_and_is_whole() {
        let mut line = line_of(&[1.0, 2.0, 3.0], 4);
        line.clear_lazily();
        line.clear();
        assert!(line.is_whole());
        assert!((0..=4).all(|offset| line.read(offset) == 0.0));
    }

    #[test]
    fn the_newest_samples_come_oldest_first_across_the_wrap() {
        let line = line_of(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], 4);
        let joined = |(a, b): (&[f32], &[f32])| [a, b].concat();
        assert_eq!(joined(line.newest(3)), [4.0, 5.0, 6.0]);
        assert_eq!(joined(line.newest(2)), [5.0, 6.0]);
        assert_eq!(joined(line.newest(4)), [3.0, 4.0, 5.0, 6.0]);
        assert_eq!(joined(line.newest(0)), [] as [f32; 0]);
    }

    #[test]
    fn read_returns_the_sample_written_offset_steps_ago() {
        let mut line = DelayLine::new(4);
        for value in 1..=6 {
            line.write_and_advance(value as f32);
        }
        assert_eq!(line.read(1), 6.0);
        assert_eq!(line.read(2), 5.0);
        assert_eq!(line.read(4), 3.0);
    }
}
