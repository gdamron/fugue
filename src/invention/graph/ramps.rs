//! What the ramps an edit starts share, cables coming in (see
//! [`super::onsets`]) and inputs gliding out (see [`super::releases`]):
//! how long they last, how far one has come, and the fixed set of slots
//! they live in, so starting, playing and ending one never allocates.

/// How long a ramp takes.
pub(crate) const RELEASE_SECONDS: f32 = 0.01;

/// A ramp's length before a sample rate is known: 10 ms at 48 kHz.
pub(super) const DEFAULT_FRAMES: u64 = 480;

/// A ramp's length in frames at `sample_rate`, at least one.
pub(super) fn ramp_frames(sample_rate: u32) -> u64 {
    ((sample_rate as f32 * RELEASE_SECONDS) as u64).max(1)
}

/// How far a ramp `frames` long that began at sample `start` has come at
/// `sample`, from 0 to 1: one step of it already taken at its first sample,
/// at its end from its last on.
#[inline]
pub(super) fn progress(start: u64, sample: u64, frames: u64) -> f32 {
    let taken = (sample.saturating_sub(start) + 1).min(frames);
    taken as f32 / frames as f32
}

/// Up to `N` values in a fixed array. Removing one puts the last in its
/// place, so their order is not kept.
pub(super) struct Slots<T, const N: usize> {
    items: [T; N],
    len: usize,
}

impl<T: Copy + Default, const N: usize> Default for Slots<T, N> {
    fn default() -> Self {
        Self {
            items: [T::default(); N],
            len: 0,
        }
    }
}

impl<T: Copy, const N: usize> Slots<T, N> {
    // `is_empty`, `len` and `at` run each sample for every module of a
    // feedback loop, so they skip the check that making a slice takes.

    /// Whether no slot is taken.
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many slots are taken.
    #[inline]
    pub(super) fn len(&self) -> usize {
        self.len
    }

    /// The value at `i`, below [`Self::len`].
    #[inline]
    pub(super) fn at(&self, i: usize) -> T {
        debug_assert!(i < self.len);
        self.items[i]
    }

    /// Whether another value would find a slot.
    pub(super) fn has_room(&self) -> bool {
        self.len < N
    }

    /// Adds `item`, or reports there is no room.
    pub(super) fn push(&mut self, item: T) -> bool {
        if !self.has_room() {
            return false;
        }
        self.items[self.len] = item;
        self.len += 1;
        true
    }

    /// Takes out the value at `i`, which the last one replaces.
    pub(super) fn swap_remove(&mut self, i: usize) -> T {
        let removed = self[i];
        self.len -= 1;
        self.items[i] = self.items[self.len];
        removed
    }

    /// Takes out the first value `is` picks.
    pub(super) fn take_first(&mut self, is: impl FnMut(&T) -> bool) -> Option<T> {
        let found = self.iter().position(is)?;
        Some(self.swap_remove(found))
    }

    /// Takes out every value `keep`, which may change them, does not.
    pub(super) fn retain_mut(&mut self, mut keep: impl FnMut(&mut T) -> bool) {
        let mut i = 0;
        while i < self.len {
            if keep(&mut self.items[i]) {
                i += 1;
            } else {
                self.swap_remove(i);
            }
        }
    }

    /// Forgets every value.
    pub(super) fn clear(&mut self) {
        self.len = 0;
    }
}

impl<T, const N: usize> std::ops::Deref for Slots<T, N> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &[T] {
        &self.items[..self.len]
    }
}

impl<T, const N: usize> std::ops::DerefMut for Slots<T, N> {
    #[inline]
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.items[..self.len]
    }
}

#[cfg(test)]
pub(super) mod test_support;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_set_takes_no_more_until_one_goes() {
        let mut slots = Slots::<u32, 3>::default();
        assert!([1, 2, 3].into_iter().all(|item| slots.push(item)));
        assert!(!slots.has_room() && !slots.push(4));
        assert_eq!(slots.take_first(|&item| item == 1), Some(1));
        assert_eq!(slots.take_first(|&item| item == 1), None);
        assert!(slots.push(4));
        assert_eq!(slots[..], [3, 2, 4]);
    }

    #[test]
    fn retaining_visits_each_value_once_whichever_go() {
        let mut slots = Slots::<u32, 6>::default();
        (0..6).for_each(|item| assert!(slots.push(item)));
        let mut seen = Vec::new();
        slots.retain_mut(|item| {
            seen.push(*item);
            *item += 10;
            *item % 2 == 1
        });
        seen.sort_unstable();
        assert_eq!(seen, [0, 1, 2, 3, 4, 5]);
        let mut left = slots.to_vec();
        left.sort_unstable();
        assert_eq!(left, [11, 13, 15]);
    }

    #[test]
    fn a_ramp_takes_its_first_step_at_once_and_stays_at_its_end() {
        assert_eq!(progress(100, 100, 480), 1.0 / 480.0);
        assert_eq!(progress(100, 339, 480), 0.5);
        assert_eq!(progress(100, 579, 480), 1.0);
        assert_eq!(progress(100, 10_000, 480), 1.0);
        assert_eq!((ramp_frames(48_000), ramp_frames(1)), (480, 1));
    }
}
