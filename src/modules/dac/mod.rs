//! DAC (Digital-to-Analog Converter) and audio output infrastructure.
//!
//! This module provides:
//! - [`DacModule`] - A sink module that collects audio for output
//! - [`DacFactory`] - Factory for creating DacModule instances
//! - [`AudioDriver`] - cpal-based audio output backend
//! - [`AudioBackend`] - Trait for custom audio backends
//! - [`NullBackend`] - Device-free backend for headless hosts
//! - [`default_sample_rate`] - Get the system's audio sample rate

#[cfg(not(target_arch = "wasm32"))]
mod device;
mod diagnostics;
#[cfg(not(target_arch = "wasm32"))]
mod driver;
#[cfg(target_arch = "wasm32")]
mod driver_wasm;
mod forced_slow;
mod inputs;
mod module;
mod null;
mod output_stage;
mod outputs;
#[cfg(not(target_arch = "wasm32"))]
mod supervisor;

#[cfg(not(target_arch = "wasm32"))]
pub use device::OUTPUT_DEVICE_ENV;
pub use diagnostics::{AudioDiagnostics, AudioDiagnosticsSnapshot, StreamErrorKind};
#[cfg(not(target_arch = "wasm32"))]
pub use driver::{default_sample_rate, AudioBackend, AudioDriver, BlockRenderFn};
#[cfg(target_arch = "wasm32")]
pub use driver_wasm::{default_sample_rate, AudioBackend, AudioDriver, BlockRenderFn};
pub(crate) use forced_slow::ForcedSlowCell;
pub use forced_slow::{ForcedSlow, FORCED_SLOW_ENV};
pub use module::{DacFactory, DacModule};
pub use null::NullBackend;
pub(crate) use null::Settle;
#[cfg(test)]
pub(crate) use output_stage::MAX_BELOW_ONE;
pub(crate) use output_stage::{device_sample, finite_or_silence, soft_clip};
