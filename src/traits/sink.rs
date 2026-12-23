//! Modules whose output the engine plays.

use super::Module;

/// A module at the end of a signal chain, whose output joins the master
/// output the engine sends on: to an audio device, a file or a stream. The
/// graph processes it as any other module, then mixes its
/// [`sink_block`](Self::sink_block).
///
/// # Example
///
/// ```rust,ignore
/// use fugue::{Module, SinkModule, MAX_BLOCK};
///
/// struct DacModule {
///     left: [f32; MAX_BLOCK],
///     right: [f32; MAX_BLOCK],
/// }
///
/// impl SinkModule for DacModule {
///     fn sink_block(&self) -> (&[f32], &[f32]) {
///         (&self.left, &self.right)
///     }
/// }
/// ```
pub trait SinkModule: Module {
    /// Returns the collected stereo output blocks after [`Module::process`].
    ///
    /// Both slices are valid for `[..frames]` after processing the block. Mono
    /// sinks return the same buffer for both channels.
    fn sink_block(&self) -> (&[f32], &[f32]);

    /// How many non-finite samples (NaN or ±inf) this sink has replaced
    /// with silence since it was built. The graph sums it over its sinks
    /// into the master meter. Sinks that never see one report zero.
    fn non_finite_samples(&self) -> u64 {
        0
    }
}
