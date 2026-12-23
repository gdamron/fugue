//! RTMP streaming tap backed by an ffmpeg subprocess.
//!
//! Audio passes through the module unchanged and is also handed off to the
//! shared streaming backend through a lock-free ring. Video can be pushed by the
//! host through [`RtmpSinkHandle::push_video_rgba`] or decoded from the optional
//! `background_video` config. Native workers own ffmpeg, media-clock pacing,
//! looping, and all socket/process I/O.
//!
//! Requires an `ffmpeg` executable in `PATH` by default. Set
//! `config.ffmpeg_path` to an explicit executable path when the host bundles or
//! discovers ffmpeg itself.

use std::any::Any;
use std::sync::Arc;

use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::module_config::ConfigKey;
use crate::modules::dac::{finite_or_silence, soft_clip};
use crate::modules::stereo_sink_ports::{StereoSinkInputs, StereoSinkOutputs, PORTS};
use crate::streaming::video::VideoPlaybackHandle;
use crate::{Module, SinkModule, MAX_BLOCK};

mod config;
mod native;
#[cfg(test)]
mod stream_tests;

pub(crate) use config::with_stream_keys;
pub use config::RtmpSinkConfig;
use native::SharedHandle;

const TYPE_ID: &str = "rtmp_sink";

/// Factory for the `rtmp_sink` module type.
pub struct RtmpSinkFactory;

impl ModuleFactory for RtmpSinkFactory {
    fn build_for_inspection(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        RtmpSinkConfig::from_json(TYPE_ID, config, sample_rate)?;
        Ok(crate::factory::inspection_sink(&PORTS, &PORTS))
    }

    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        config::RTMP_KEYS
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let (sink, handle) = native::build(config, sample_rate)?;

        Ok(ModuleBuildResult {
            module: GraphModule::Sink(Box::new(sink)),
            handles: vec![(
                "handle".to_string(),
                Arc::new(handle) as Arc<dyn Any + Send + Sync>,
            )],
            control_surface: None,
            sink: Some(()),
        })
    }

    fn is_sink(&self) -> bool {
        true
    }

    fn input_ports(&self) -> Option<&'static [&'static str]> {
        Some(&PORTS)
    }

    fn output_ports(&self) -> Option<&'static [&'static str]> {
        Some(&PORTS)
    }
}

/// A tap that passes its audio through and streams it with video over RTMP.
pub struct RtmpSink {
    inputs: StereoSinkInputs,
    outputs: StereoSinkOutputs,
    shared: SharedHandle,
    soft_clip: bool,
    monitor: bool,
    silence: [f32; MAX_BLOCK],
    /// Non-finite samples replaced with silence since the sink was built.
    non_finite_samples: u64,
}

/// What a stream has delivered so far.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RtmpSinkStats {
    /// Audio frames handed to the encoder.
    pub audio_frames_sent: usize,
    /// Audio frames dropped because the encoder fell behind.
    pub audio_frames_dropped: usize,
    /// Video frames handed to the encoder.
    pub video_frames_sent: usize,
    /// Video frames dropped because the encoder fell behind.
    pub video_frames_dropped: usize,
    /// Times the encoder was started again after it failed.
    pub restarts: usize,
    /// The latest failure, with the stream's address and key removed.
    pub last_error: Option<String>,
}

/// Control over a running stream from any thread but the audio thread.
#[derive(Clone)]
pub struct RtmpSinkHandle {
    shared: SharedHandle,
}

impl RtmpSink {
    fn from_shared(shared: SharedHandle, soft_clip: bool, monitor: bool) -> (Self, RtmpSinkHandle) {
        let sink = Self {
            inputs: StereoSinkInputs::new(),
            outputs: StereoSinkOutputs::new(),
            shared: shared.clone(),
            soft_clip,
            monitor,
            silence: [0.0; MAX_BLOCK],
            non_finite_samples: 0,
        };
        let handle = RtmpSinkHandle { shared };
        (sink, handle)
    }

    /// The same sink, playing what it streams or not.
    pub fn with_monitor(mut self, monitor: bool) -> Self {
        self.monitor = monitor;
        self
    }

    /// The same sink, soft-clipping the streamed audio or not.
    pub fn with_soft_clip(mut self, soft_clip: bool) -> Self {
        self.soft_clip = soft_clip;
        self
    }
}

impl Drop for RtmpSink {
    fn drop(&mut self) {
        self.shared.stop();
    }
}

impl Module for RtmpSink {
    fn name(&self) -> &str {
        "RtmpSink"
    }

    fn process(&mut self, frames: usize) -> bool {
        let stopping = self.shared.is_stopping();
        let mut replaced = 0;
        for i in 0..frames {
            let left = finite_or_silence(self.inputs.audio_left(i), &mut replaced);
            let right = finite_or_silence(self.inputs.audio_right(i), &mut replaced);
            self.outputs.set(i, left, right);

            if !stopping {
                let (stream_left, stream_right) = if self.soft_clip {
                    (soft_clip(left), soft_clip(right))
                } else {
                    (left, right)
                };
                self.shared.push_audio(stream_left, stream_right);
            }
        }
        self.non_finite_samples += replaced;
        true
    }

    fn inputs(&self) -> &[&str] {
        &PORTS
    }

    fn outputs(&self) -> &[&str] {
        &PORTS
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        self.inputs.block_mut(index)
    }

    fn output_block(&self, index: usize) -> &[f32] {
        self.outputs.block(index)
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        self.inputs.set(port, value)
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(port)
    }
}

impl SinkModule for RtmpSink {
    fn sink_block(&self) -> (&[f32], &[f32]) {
        if self.monitor {
            (self.outputs.left_block(), self.outputs.right_block())
        } else {
            (&self.silence, &self.silence)
        }
    }

    fn non_finite_samples(&self) -> u64 {
        self.non_finite_samples
    }
}

impl RtmpSinkHandle {
    /// Pushes one output-sized RGBA frame directly to the stream queue.
    pub fn push_video_rgba(&self, frame: &[u8]) -> Result<(), String> {
        self.shared.push_video_rgba(frame)
    }

    /// Returns whether this sink was configured with a background video.
    pub fn has_background_video(&self) -> bool {
        self.shared.background_video().is_some()
    }

    /// Starts or resumes background video playback.
    pub fn play_background_video(&self) -> Result<(), String> {
        self.background_video()?.play();
        Ok(())
    }

    /// Pauses background video playback without affecting audio streaming.
    pub fn pause_background_video(&self) -> Result<(), String> {
        self.background_video()?.pause();
        Ok(())
    }

    /// Rewinds the background video and resumes playback from its first frame.
    pub fn restart_background_video(&self) -> Result<(), String> {
        self.background_video()?.restart();
        Ok(())
    }

    /// Enables or disables looping at the next end-of-file boundary.
    pub fn set_background_video_loop(&self, enabled: bool) -> Result<(), String> {
        self.background_video()?.set_loop_enabled(enabled);
        Ok(())
    }

    fn background_video(&self) -> Result<&VideoPlaybackHandle, String> {
        (self.shared.background_video()).ok_or_else(|| "this stream has no background video".into())
    }

    /// Stops workers, drains the streaming backend, and returns final statistics.
    pub fn finish(&self) -> RtmpSinkStats {
        self.shared.finish();
        self.stats()
    }

    /// Returns a snapshot of stream and background-video diagnostics.
    pub fn stats(&self) -> RtmpSinkStats {
        self.shared.stats().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_registry_lists_rtmp_sink() {
        let registry = crate::ModuleRegistry::default();
        assert!(registry.has_type("rtmp_sink"));
        assert!(registry.is_sink("rtmp_sink"));
        assert_eq!(registry.factory_input_ports("rtmp_sink"), Some(&PORTS[..]));
        assert_eq!(registry.factory_output_ports("rtmp_sink"), Some(&PORTS[..]));
    }
}
