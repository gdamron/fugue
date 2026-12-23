//! YouTube Live streaming preset backed by the shared RTMP/ffmpeg pipeline.
//!
//! `youtube_sink` is a composable audio tap with YouTube-compatible RTMPS,
//! codec, bitrate, and video defaults. It accepts a stream key directly or,
//! preferably, resolves one from the environment. YouTube broadcast creation
//! and scheduling remain the responsibility of YouTube Studio.

use std::any::Any;
use std::sync::Arc;

use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::module_config::ConfigKey;

use super::rtmp_sink::{with_stream_keys, RtmpSink, RtmpSinkHandle, RtmpSinkStats};
use super::stereo_sink_ports::PORTS;

mod native;

const TYPE_ID: &str = "youtube_sink";
const STREAM_KEY: ConfigKey = ConfigKey::text("stream_key");
const STREAM_KEY_ENV: ConfigKey = ConfigKey::text("stream_key_env");
const SERVER_URL: ConfigKey = ConfigKey::text("server_url");
const CONFIG_KEYS: [ConfigKey; 19] = with_stream_keys(&[STREAM_KEY, STREAM_KEY_ENV, SERVER_URL]);

/// Factory for the native `youtube_sink` module type.
pub struct YoutubeSinkFactory;

impl ModuleFactory for YoutubeSinkFactory {
    fn build_for_inspection(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        native::from_json_with_env(config, sample_rate, |name| std::env::var(name).ok())?;
        Ok(crate::factory::inspection_sink(&PORTS, &PORTS))
    }

    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        &CONFIG_KEYS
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

/// YouTube's module implementation reuses the RTMP streaming tap.
pub type YoutubeSink = RtmpSink;
/// Runtime handle for YouTube video input, lifecycle, and diagnostics.
pub type YoutubeSinkHandle = RtmpSinkHandle;
/// Snapshot of YouTube stream delivery statistics.
pub type YoutubeSinkStats = RtmpSinkStats;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_registry_lists_youtube_sink() {
        let registry = crate::ModuleRegistry::default();
        assert!(registry.has_type("youtube_sink"));
        assert!(registry.is_sink("youtube_sink"));
        assert_eq!(
            registry.factory_input_ports("youtube_sink"),
            Some(&PORTS[..])
        );
        assert_eq!(
            registry.factory_output_ports("youtube_sink"),
            Some(&PORTS[..])
        );
    }
}
