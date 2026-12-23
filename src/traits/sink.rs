//! Modules whose output the engine plays.

use super::Module;

/// A module that collects output for external destinations.
///
/// Sink modules are the final stage in signal chains, sending audio to
/// destinations like audio devices (DAC), files, or network streams.
/// They drive the pull-based processing: the signal graph pulls from
/// all sink modules each sample, which triggers recursive processing
/// of their upstream dependencies.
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
    /// Both slices are valid for `[..frames]` after processing the block. The
    /// signal graph mixes these into the engine's interleaved output. Mono
    /// sinks return the same buffer for both channels.
    fn sink_block(&self) -> (&[f32], &[f32]);

    /// How many non-finite samples (NaN or ±inf) this sink has replaced
    /// with silence since it was built. The graph sums it over its sinks
    /// into the master meter. Sinks that never see one report zero.
    fn non_finite_samples(&self) -> u64 {
        0
    }
}
