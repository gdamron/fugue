//! YouTube-specific configuration mapped onto the shared RTMP sink.

use serde_json::{Map, Value};

use super::{SERVER_URL, STREAM_KEY, STREAM_KEY_ENV, TYPE_ID};
use crate::module_config::{ConfigKey, ConfigReader};
use crate::modules::rtmp_sink::{RtmpSink, RtmpSinkConfig, RtmpSinkHandle};
use crate::streaming::ffmpeg::FfmpegStreamBackend;

const DEFAULT_SERVER_URL: &str = "rtmps://a.rtmps.youtube.com:443/live2";
const DEFAULT_STREAM_KEY_ENV: &str = "YOUTUBE_STREAM_KEY";

pub(super) fn build(
    config: &Value,
    sample_rate: u32,
) -> Result<(RtmpSink, RtmpSinkHandle), Box<dyn std::error::Error>> {
    let config = from_json_with_env(config, sample_rate, |name| std::env::var(name).ok())?;
    FfmpegStreamBackend::validate_ffmpeg(&config.ffmpeg_path)?;
    RtmpSink::new_native_with_options(config, true, true)
}

/// The sink's config with YouTube's defaults and its stream key, which `env`
/// looks up by variable name.
pub(super) fn from_json_with_env(
    config: &Value,
    sample_rate: u32,
    env: impl Fn(&str) -> Option<String>,
) -> Result<RtmpSinkConfig, Box<dyn std::error::Error>> {
    let reader = ConfigReader::new(TYPE_ID, config);
    // Without its nulls, which read as absent, so the defaults below fill in.
    let mut mapped: Map<String, Value> = match config {
        Value::Null => Map::new(),
        Value::Object(values) => (values.iter())
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        _ => return Err("youtube_sink config must be an object".into()),
    };

    if mapped.contains_key("url") {
        return Err("youtube_sink config.url is unsupported; use config.server_url".into());
    }

    let stream_key_env = nonempty_text(&reader, &STREAM_KEY_ENV)?;
    let inline_stream_key = nonempty_text(&reader, &STREAM_KEY)?;
    let stream_key = if let Some(name) = stream_key_env {
        env(name)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                format!("youtube_sink stream key environment variable {name} is missing or empty")
            })?
    } else if let Some(stream_key) = inline_stream_key {
        stream_key.to_string()
    } else {
        env(DEFAULT_STREAM_KEY_ENV)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                format!(
                    "youtube_sink requires config.stream_key or environment variable {DEFAULT_STREAM_KEY_ENV}"
                )
            })?
    };

    let server_url = nonempty_text(&reader, &SERVER_URL)?
        .unwrap_or(DEFAULT_SERVER_URL)
        .trim_end_matches('/');
    if !server_url.starts_with("rtmps://") || server_url.len() == "rtmps://".len() {
        return Err("youtube_sink config.server_url must be a valid rtmps:// URL".into());
    }
    if server_url.chars().any(char::is_whitespace) {
        return Err("youtube_sink config.server_url must not contain whitespace".into());
    }

    mapped.remove("stream_key_env");
    mapped.remove("stream_key");
    mapped.remove("server_url");
    mapped.insert(
        "url".to_string(),
        Value::String(format!("{server_url}/{}", stream_key.trim())),
    );
    if !["width", "height", "resolution"]
        .iter()
        .any(|key| mapped.contains_key(*key))
    {
        mapped.insert("resolution".to_string(), "1920x1080".into());
    }
    let defaults: [(&str, Value); 6] = [
        ("fps", 30.into()),
        ("video_encoder", "libx264".into()),
        ("audio_encoder", "aac".into()),
        ("video_bitrate", 10_000.into()),
        ("audio_bitrate", 128.into()),
        ("gop_duration", 2.into()),
    ];
    for (key, value) in defaults {
        mapped.entry(key).or_insert(value);
    }

    RtmpSinkConfig::from_json(TYPE_ID, &Value::Object(mapped), sample_rate)
}

/// The text at `key`, trimmed; empty text is refused.
fn nonempty_text<'a>(
    config: &ConfigReader<'a>,
    key: &ConfigKey,
) -> Result<Option<&'a str>, Box<dyn std::error::Error>> {
    // Refused without the value, which may be the stream key.
    let text = (config.text(key))
        .map_err(|_| format!("youtube_sink config '{}' expects text", key.key))?;
    match text.map(str::trim) {
        Some("") => Err(format!("youtube_sink config.{} must not be empty", key.key).into()),
        text => Ok(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn applies_youtube_defaults_from_default_environment_variable() {
        let config = from_json_with_env(&json!({}), 48_000, |name| {
            (name == DEFAULT_STREAM_KEY_ENV).then(|| "default-key".to_string())
        })
        .unwrap();

        assert_eq!(
            config.url,
            "rtmps://a.rtmps.youtube.com:443/live2/default-key"
        );
        assert_eq!((config.width, config.height), (1920, 1080));
        assert_eq!(config.fps, 30);
        assert_eq!(config.video_encoder, "libx264");
        assert_eq!(config.audio_encoder, "aac");
        assert_eq!(config.video_bitrate, "10000k");
        assert_eq!(config.audio_bitrate, "128k");
        assert_eq!(config.gop_duration, 2);
    }

    #[test]
    fn a_null_value_reads_as_an_absent_key() {
        let env = |name: &str| (name == DEFAULT_STREAM_KEY_ENV).then(|| "key".to_string());
        let absent = from_json_with_env(&json!({}), 48_000, env).unwrap();
        let mut nulls = Map::new();
        for key in super::super::CONFIG_KEYS {
            nulls.insert(key.key.to_string(), Value::Null);
        }
        nulls.insert("url".to_string(), Value::Null);
        let read = from_json_with_env(&Value::Object(nulls), 48_000, env).unwrap();
        assert_eq!(read, absent);
    }

    #[test]
    fn explicit_environment_source_wins_over_inline_key() {
        let config = from_json_with_env(
            &json!({
                "stream_key_env": "CUSTOM_YOUTUBE_KEY",
                "stream_key": "inline-key"
            }),
            48_000,
            |name| (name == "CUSTOM_YOUTUBE_KEY").then(|| "environment-key".to_string()),
        )
        .unwrap();

        assert!(config.url.ends_with("/environment-key"));
        assert!(!config.url.contains("inline-key"));
    }

    #[test]
    fn inline_key_and_encoding_overrides_are_supported() {
        let config = from_json_with_env(
            &json!({
                "stream_key": "inline-key",
                "server_url": "rtmps://backup.example.test:443/live/",
                "resolution": "1280x720",
                "fps": 60,
                "video_bitrate": 6000,
                "background_video": "./loop.mp4",
                "tee_to_disk": "./broadcast.mkv"
            }),
            44_100,
            |_| None,
        )
        .unwrap();

        assert_eq!(
            config.url,
            "rtmps://backup.example.test:443/live/inline-key"
        );
        assert_eq!((config.width, config.height), (1280, 720));
        assert_eq!(config.fps, 60);
        assert_eq!(config.video_bitrate, "6000k");
        assert_eq!(config.sample_rate, 44_100);
        assert_eq!(config.background_video.as_deref(), Some("./loop.mp4"));
        assert_eq!(config.tee_to_disk.as_deref(), Some("./broadcast.mkv"));
    }

    #[test]
    fn numbers_are_refused_in_the_youtube_sink_name() {
        let config = json!({ "stream_key": "key", "fps": 59.5 });
        let error = from_json_with_env(&config, 48_000, |_| None).unwrap_err();
        assert_eq!(
            error.to_string(),
            "youtube_sink config 'fps' expects a whole number from 0 to 4294967295, got 59.5"
        );
    }

    #[test]
    fn rejects_missing_keys_and_insecure_server_urls_without_echoing_secrets() {
        let missing = from_json_with_env(&json!({}), 48_000, |_| None)
            .unwrap_err()
            .to_string();
        assert!(missing.contains(DEFAULT_STREAM_KEY_ENV));

        let insecure = from_json_with_env(
            &json!({
                "stream_key": "do-not-echo-this",
                "server_url": "rtmp://example.test/live"
            }),
            48_000,
            |_| None,
        )
        .unwrap_err()
        .to_string();
        assert!(insecure.contains("rtmps://"));
        assert!(!insecure.contains("do-not-echo-this"));

        let mistyped = json!({ "stream_key": ["do-not-echo-this"] });
        let refused = from_json_with_env(&mistyped, 48_000, |_| None).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "youtube_sink config 'stream_key' expects text"
        );
    }

    #[test]
    fn rejects_missing_explicit_environment_even_with_inline_fallback() {
        let error = from_json_with_env(
            &json!({
                "stream_key_env": "MISSING_KEY",
                "stream_key": "inline-key"
            }),
            48_000,
            |_| None,
        )
        .unwrap_err()
        .to_string();

        assert!(error.contains("MISSING_KEY"));
        assert!(!error.contains("inline-key"));
    }

    #[test]
    fn streams_black_video_without_changing_audio_pass_through() {
        use crate::streaming::ffmpeg::fake::FakeEncoder;
        use crate::streaming::video::fake::{FakeDecoders, FakeRun, SteppedClock};
        use crate::Module;

        let config = from_json_with_env(
            &json!({
                "stream_key": "fake-key",
                "server_url": "rtmps://example.test:443/live",
                "width": 2,
                "height": 2,
                "fps": 50,
                "buffer_frames": 64,
                "video_queue_frames": 2,
                "monitor": true
            }),
            48_000,
            |_| None,
        )
        .unwrap();
        let fake = FakeEncoder::default();
        let clock = SteppedClock::new();
        let no_background = FakeDecoders::new(&clock, vec![FakeRun::fail_to_start("unused")]);
        let (mut sink, handle, _) =
            RtmpSink::with_fakes(config, &fake, true, clock.runtime(&no_background)).unwrap();

        sink.set_input("audio_left", 0.25).unwrap();
        sink.set_input("audio_right", -0.5).unwrap();
        sink.process(1);
        assert_eq!(sink.get_output("audio_left").unwrap(), 0.25);
        assert_eq!(sink.get_output("audio_right").unwrap(), -0.5);

        clock.settle();
        clock.advance(std::time::Duration::from_millis(20) - std::time::Duration::from_nanos(1));
        clock.advance(std::time::Duration::from_nanos(1));
        let stats = handle.finish();
        let session = &fake.sessions()[0];
        assert_eq!(session.audio_frames(), [(0.25, -0.5)]);
        // 50 fps: a frame at once and the next 20 ms later, not before.
        assert_eq!(session.video, [vec![0; 16], vec![0; 16]]);
        assert_eq!(stats.video_frames_dropped, 0, "{stats:?}");
        assert_eq!(stats.last_error, None, "{stats:?}");
    }

    #[cfg(unix)]
    mod unix_streaming {
        use super::*;
        use crate::{Module, MAX_BLOCK};
        use std::time::Duration;

        #[test]
        #[ignore = "requires an operator-created YouTube broadcast and explicit opt-in"]
        fn real_youtube_ingestion_smoke() {
            if std::env::var("FUGUE_YOUTUBE_SINK_REAL_FFMPEG")
                .ok()
                .as_deref()
                != Some("1")
            {
                eprintln!("set FUGUE_YOUTUBE_SINK_REAL_FFMPEG=1 to enable this smoke test");
                return;
            }

            let config =
                from_json_with_env(&json!({}), 48_000, |name| std::env::var(name).ok()).unwrap();
            FfmpegStreamBackend::validate_ffmpeg(&config.ffmpeg_path).unwrap();
            let (mut sink, handle) = RtmpSink::new_native_with_options(config, true, true).unwrap();
            let smoke_seconds = std::env::var("FUGUE_YOUTUBE_SMOKE_SECONDS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(15);
            let block_frames = 480;
            let block_duration = Duration::from_millis(10);
            let blocks = smoke_seconds * 100;
            let mut phase = 0.0_f32;
            let phase_step = 440.0 * std::f32::consts::TAU / 48_000.0;

            for _ in 0..blocks {
                let mut samples = [0.0_f32; MAX_BLOCK];
                for sample in &mut samples[..block_frames] {
                    *sample = phase.sin() * 0.05;
                    phase = (phase + phase_step) % std::f32::consts::TAU;
                }
                sink.input_block_mut(1)[..block_frames].copy_from_slice(&samples[..block_frames]);
                sink.input_block_mut(2)[..block_frames].copy_from_slice(&samples[..block_frames]);
                sink.process(block_frames);
                std::thread::sleep(block_duration);
            }

            let stats = handle.finish();
            assert!(stats.audio_frames_sent > 0, "{stats:?}");
            assert!(stats.video_frames_sent > 0, "{stats:?}");
            assert_eq!(stats.last_error, None, "{stats:?}");
        }
    }
}
