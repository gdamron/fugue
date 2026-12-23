//! Observers of the mixed master output.
//!
//! The audio thread hands each finished block to [`MasterObservers::observe`]
//! and nothing else; off-thread samplers read what the observers collected.
//! Adding an observer means adding it here, not threading another field
//! through every place a graph is built.

use std::sync::Arc;

use crate::modules::dac::device_sample;

#[cfg(test)]
mod level_tests;
mod levels;
#[cfg(test)]
mod loom_tests;

pub use levels::MasterLevels;
use levels::{BlockLevels, LevelMeter};

/// The atomics, lock and yield the level meter is built on. The loom models
/// compile the same source file against loom's versions instead.
mod sync {
    pub(super) use std::sync::atomic::{AtomicU64, Ordering};
    pub(super) use std::sync::Mutex;
    pub(super) use std::thread::yield_now;

    pub(super) use crate::audio_thread::debug_assert_control_thread;
}

/// Everything that watches the master output, shared between the audio-thread
/// graph and the runtime handle that samplers read through. Clones share state.
#[derive(Clone, Default)]
pub(crate) struct MasterObservers {
    /// Peak and RMS per meter window, drained into `MeterLevel` events.
    pub(crate) levels: Arc<LevelMeter>,
    /// Mono tap for spectrogram analysis. Only a live runtime has one: an
    /// offline render has no analyser to feed, so it carries no ring.
    #[cfg(feature = "spectrogram")]
    pub(crate) spectrum: Option<crate::spectrum::SpectrumTap>,
}

impl MasterObservers {
    /// Observers for a live runtime, which off-thread samplers can read.
    pub(crate) fn live() -> Self {
        Self {
            levels: Arc::default(),
            #[cfg(feature = "spectrogram")]
            spectrum: Some(crate::spectrum::SpectrumTap::new()),
        }
    }

    /// Audio thread: fold one mixed block, which ends at `end_frame` on the
    /// audio clock, into every observer. `non_finite_samples` is the total
    /// the graph's sinks have replaced with silence so far.
    ///
    /// Lock-free and allocation-free. Peak and sum of squares are measured
    /// over buffers already in hand and handed to the level meter with two
    /// atomic adds; the spectrum tap is a single relaxed load unless an
    /// analyser is reading.
    #[inline]
    pub(crate) fn observe(
        &self,
        left: &[f32],
        right: &[f32],
        frames: usize,
        end_frame: u64,
        non_finite_samples: u64,
    ) {
        let (left_peak, left_sum_of_squares) = channel_levels(&left[..frames]);
        let (right_peak, right_sum_of_squares) = channel_levels(&right[..frames]);
        let block = BlockLevels {
            left_peak,
            right_peak,
            left_sum_of_squares,
            right_sum_of_squares,
            frames: frames as u32,
        };
        self.levels.observe(&block, end_frame);
        self.levels.count_non_finite(non_finite_samples);

        #[cfg(feature = "spectrogram")]
        if let Some(spectrum) = &self.spectrum {
            spectrum.observe_block(left, right, frames);
        }
    }
}

/// Independent running sums per channel. A float sum may not be reordered,
/// so one running total is a chain of dependent adds; this many short chains
/// let the compiler vectorize it.
const LANES: usize = 8;

/// One channel's peak magnitude and sum of squares over a block. The peak
/// reads the mix before the output stage, so overs show above 1.0, and
/// skips a NaN sample. The sum of squares reads what the DAC sends, each
/// sample through [`device_sample`] (clamped, non-finite silenced), so the
/// RMS is the loudness heard, as a player measuring the device samples
/// reads it. Two tight loops over the block, which is already in cache:
/// each vectorizes, where one loop doing both measured over twice as slow.
fn channel_levels(samples: &[f32]) -> (f32, f32) {
    let peak = samples
        .iter()
        .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
    let heard = |sample: &f32| {
        let sample = device_sample(*sample);
        sample * sample
    };
    let (chunks, rest) = samples.as_chunks::<LANES>();
    let tail: f32 = rest.iter().map(heard).sum();
    let mut sums = [0.0f32; LANES];
    for chunk in chunks {
        for (sum, sample) in sums.iter_mut().zip(chunk) {
            *sum += heard(sample);
        }
    }
    (peak, sums.iter().sum::<f32>() + tail)
}
