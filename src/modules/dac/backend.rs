//! What a runtime needs of an audio output.

use std::sync::Arc;

use super::{AudioDiagnostics, ForcedSlow};
#[cfg(doc)]
use crate::MAX_BLOCK;

/// Renders a block of `frames` planar stereo samples, where
/// `frames == left.len() == right.len()`. Called from the audio thread.
pub type BlockRenderFn = Box<dyn FnMut(&mut [f32], &mut [f32]) + Send>;

/// Where a running invention's audio goes: a device, a file, a stream.
///
/// # Example
///
/// ```rust,no_run
/// use fugue::{AudioBackend, AudioDriver};
///
/// let mut audio = AudioDriver::new()?;
/// audio.start(Box::new(|left, right| {
///     left.fill(0.0);
///     right.fill(0.0);
/// }))?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub trait AudioBackend: Send {
    /// Returns the sample rate of the audio backend in Hz.
    fn sample_rate(&self) -> u32;

    /// Starts audio output with the given block render function.
    ///
    /// `render` is called from the audio thread to fill planar stereo output:
    /// `render(left, right)` with `left.len() == right.len()`. Backends may call
    /// it with any block length up to [`MAX_BLOCK`]. A zero-length call
    /// renders nothing and advances no time, but takes up the changes made so
    /// far and applies the control writes due now, as
    /// [`NullBackend`](super::NullBackend) does after each change.
    fn start(&mut self, render: BlockRenderFn) -> Result<(), Box<dyn std::error::Error>>;

    /// Stops audio output.
    ///
    /// Drop the render function on a control thread, never on the audio
    /// thread, and never while holding a lock a control thread may hold:
    /// dropping it tears the graph down, which takes the live graph's
    /// publisher lock to close it to further changes.
    fn stop(&mut self);

    /// Returns live callback diagnostics when the backend can collect them.
    /// A backend that has them is a device that paces the render: the
    /// runtime measures how much of each callback's time rendering takes.
    fn diagnostics(&self) -> Option<Arc<AudioDiagnostics>> {
        None
    }

    /// The test hook the backend asks the render to start with, once
    /// started (see [`ForcedSlow`]); off unless a test says otherwise. On
    /// wasm32 the page sets it on the engine instead.
    fn forced_slow(&self) -> ForcedSlow {
        ForcedSlow::Off
    }
}
