//! The lock-free ring an output sink hands its audio to a worker thread
//! through.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// A single-producer, single-consumer ring of stereo frames, each packed into
/// one atomic word. A full ring drops the newest frame and counts it, so the
/// audio thread never waits.
pub(crate) struct StereoFrameRing {
    /// One more than the ring holds: a full ring keeps one slot empty.
    slots: Box<[AtomicU64]>,
    /// Next slot to read. Written only by the consumer.
    read_index: AtomicUsize,
    /// Next slot to write. Written only by the producer.
    write_index: AtomicUsize,
    dropped: AtomicUsize,
}

impl StereoFrameRing {
    /// A ring that holds `frames` frames. Control thread only: allocates.
    pub(crate) fn new(frames: usize) -> Self {
        Self {
            slots: (0..=frames).map(|_| AtomicU64::new(0)).collect(),
            read_index: AtomicUsize::new(0),
            write_index: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
        }
    }

    /// Producer: queues a frame, or drops it when the ring is full. Wait-free.
    #[inline]
    pub(crate) fn push(&self, left: f32, right: f32) {
        let write = self.write_index.load(Ordering::Relaxed);
        let next = self.advance(write);
        // Acquire pairs with `pop`'s Release: the slot has been read.
        if next == self.read_index.load(Ordering::Acquire) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.slots[write].store(pack(left, right), Ordering::Relaxed);
        // Release pairs with `pop`'s Acquire: the frame is published.
        self.write_index.store(next, Ordering::Release);
    }

    /// Consumer: takes the oldest frame.
    pub(crate) fn pop(&self) -> Option<(f32, f32)> {
        let read = self.read_index.load(Ordering::Relaxed);
        if read == self.write_index.load(Ordering::Acquire) {
            return None;
        }
        let frame = unpack(self.slots[read].load(Ordering::Relaxed));
        self.read_index.store(self.advance(read), Ordering::Release);
        Some(frame)
    }

    /// Whether no frame is waiting.
    pub(crate) fn is_empty(&self) -> bool {
        self.read_index.load(Ordering::Acquire) == self.write_index.load(Ordering::Acquire)
    }

    /// Frames waiting.
    pub(crate) fn len(&self) -> usize {
        let read = self.read_index.load(Ordering::Acquire);
        let write = self.write_index.load(Ordering::Acquire);
        (write + self.slots.len() - read) % self.slots.len()
    }

    /// Consumer: counts a frame it took and could not keep as dropped.
    pub(crate) fn lose_one(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    /// Frames dropped so far, most because the ring was full.
    pub(crate) fn dropped(&self) -> usize {
        self.dropped.load(Ordering::Relaxed)
    }

    #[inline]
    fn advance(&self, index: usize) -> usize {
        let next = index + 1;
        if next == self.slots.len() {
            0
        } else {
            next
        }
    }
}

#[inline]
fn pack(left: f32, right: f32) -> u64 {
    (u64::from(left.to_bits()) << 32) | u64::from(right.to_bits())
}

#[inline]
fn unpack(frame: u64) -> (f32, f32) {
    (
        f32::from_bits((frame >> 32) as u32),
        f32::from_bits(frame as u32),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_come_out_in_order_across_the_wrap() {
        let ring = StereoFrameRing::new(2);
        for i in 0..10 {
            let frame = (i as f32, -(i as f32));
            ring.push(frame.0, frame.1);
            ring.push(0.5, f32::MIN_POSITIVE);
            assert_eq!(ring.pop(), Some(frame));
            assert_eq!(ring.pop(), Some((0.5, f32::MIN_POSITIVE)));
            assert!(ring.is_empty());
        }
        assert_eq!(ring.pop(), None);
        assert_eq!(ring.dropped(), 0);
    }

    #[test]
    fn a_ring_holds_what_it_was_asked_to_and_drops_the_newest_frames_past_it() {
        for holds in [1, 2, 3] {
            let ring = StereoFrameRing::new(holds);
            for i in 0..holds + 2 {
                ring.push(i as f32, 0.0);
            }
            assert_eq!(ring.dropped(), 2);
            let kept: Vec<_> = std::iter::from_fn(|| ring.pop()).map(|f| f.0).collect();
            let oldest: Vec<_> = (0..holds).map(|i| i as f32).collect();
            assert_eq!(kept, oldest);
            ring.push(9.0, 0.0);
            assert_eq!(ring.pop(), Some((9.0, 0.0)), "a drained ring takes more");
        }
    }
}
