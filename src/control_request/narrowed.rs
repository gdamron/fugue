//! The ranges a piece narrows its controls to.
//!
//! A module's declared range is its type's, in a table every instance
//! shares. A piece may hold a control of one instance within less, so the
//! narrower range is kept beside that instance's values, in its
//! [`ControlCells`](super::ControlCells), and holds every write that
//! changes the control: a request, a staged write, a replayed one,
//! automation, and a value taken over from the instance it replaces. A
//! payload setting several controls whole (a melody's `degrees`) writes
//! past it, so a piece may not narrow one of those.
//!
//! Most pieces narrow nothing, so the words are allocated with the first
//! range set, on a control thread; until then a write reads one empty slot.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use super::request::{ControlIndex, RtValue};

/// Not narrowed: as bits, a range from NaN to NaN, which none is.
const NONE: u64 = u64::MAX;

/// Each control's narrowed range, its two ends in one word, so a reader
/// never sees the ends of two ranges.
#[derive(Default)]
pub(super) struct Narrowed(OnceLock<Box<[AtomicU64]>>);

impl Narrowed {
    /// Makes room for a range on each of `count` controls. Allocates the
    /// first time: control thread.
    pub(super) fn make_room(&self, count: usize) {
        self.0
            .get_or_init(|| (0..count).map(|_| AtomicU64::new(NONE)).collect());
    }

    /// Narrows `index` to `range`, or lifts what narrows it. Ignored with
    /// no room made. Allocation- and lock-free.
    pub(super) fn set(&self, index: ControlIndex, range: Option<(f32, f32)>) {
        let word = self.0.get().and_then(|w| w.get(usize::from(index.0)));
        if let Some(word) = word {
            let bits = range.map_or(NONE, |(min, max)| {
                (u64::from(min.to_bits()) << 32) | u64::from(max.to_bits())
            });
            word.store(bits, Ordering::Release);
        }
    }

    /// What `index` is narrowed to. Allocation- and lock-free.
    #[inline]
    pub(super) fn get(&self, index: ControlIndex) -> Option<(f32, f32)> {
        let words = self.0.get()?;
        let bits = words.get(usize::from(index.0))?.load(Ordering::Acquire);
        (bits != NONE).then(|| {
            (
                f32::from_bits((bits >> 32) as u32),
                f32::from_bits(bits as u32),
            )
        })
    }

    /// Whether any control was ever narrowed.
    pub(super) fn any(&self) -> bool {
        self.0.get().is_some()
    }

    /// `value`, a write to `index`, held within what narrows it. Only a
    /// number is ever narrowed. Allocation- and lock-free.
    #[inline]
    pub(super) fn hold(&self, index: ControlIndex, value: RtValue) -> RtValue {
        match (value, self.get(index)) {
            (RtValue::F32(number), Some((min, max))) => RtValue::F32(number.max(min).min(max)),
            _ => value,
        }
    }
}

#[cfg(test)]
mod tests;
