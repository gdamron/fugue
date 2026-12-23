//! The config `rtmp_sink` reads, and `youtube_sink` once it has filled in its
//! own defaults.

use std::fmt::Display;
use std::path::PathBuf;

use crate::module_config::{ConfigInt, ConfigKey, ConfigReader};
use crate::streaming::ffmpeg::{
    FfmpegStreamConfig, DEFAULT_AUDIO_BUFFER_FRAMES, DEFAULT_VIDEO_QUEUE_FRAMES,
};
use crate::streaming::video::VideoPlaybackConfig;

type Refused = Box<dyn std::error::Error>;

const WIDTH: ConfigKey = ConfigKey::int::<u32>("width");
const HEIGHT: ConfigKey = ConfigKey::int::<u32>("height");
const FPS: ConfigKey = ConfigKey::int::<u32>("fps");
const GOP_DURATION: ConfigKey = ConfigKey::int::<u32>("gop_duration");
const BUFFER_FRAMES: ConfigKey = ConfigKey::int::<usize>("buffer_frames");
const VIDEO_QUEUE_FRAMES: ConfigKey = ConfigKey::int::<usize>("video_queue_frames");
// Whole kbps, or text such as "2500k".
const VIDEO_BITRATE: ConfigKey = ConfigKey::int::<u64>("video_bitrate");
const AUDIO_BITRATE: ConfigKey = ConfigKey::int::<u64>("audio_bitrate");
const MONITOR: ConfigKey = ConfigKey::boolean("monitor");
const SOFT_CLIP: ConfigKey = ConfigKey::boolean("soft_clip");

/// The keys both stream sinks take.
const STREAM_KEYS: [ConfigKey; 16] = [
    WIDTH,
    HEIGHT,
    FPS,
    GOP_DURATION,
    BUFFER_FRAMES,
    VIDEO_QUEUE_FRAMES,
    VIDEO_BITRATE,
    AUDIO_BITRATE,
    MONITOR,
    SOFT_CLIP,
    ConfigKey::text("resolution"),
    ConfigKey::text("ffmpeg_path"),
    ConfigKey::text("tee_to_disk"),
    ConfigKey::text("video_encoder"),
    ConfigKey::text("audio_encoder"),
    ConfigKey::text("background_video"),
];

/// The keys of `rtmp_sink`.
pub(super) const RTMP_KEYS: &[ConfigKey; 17] = &with_stream_keys(&[ConfigKey::text("url")]);

/// `own`, then the keys both stream sinks take: `N` in all.
pub(crate) const fn with_stream_keys<const N: usize>(own: &[ConfigKey]) -> [ConfigKey; N] {
    assert!(N == own.len() + STREAM_KEYS.len());
    let mut keys = [STREAM_KEYS[0]; N];
    let mut i = 0;
    while i < N {
        keys[i] = if i < own.len() {
            own[i]
        } else {
            STREAM_KEYS[i - own.len()]
        };
        i += 1;
    }
    keys
}

/// How an [`RtmpSink`](super::RtmpSink) encodes and where it streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtmpSinkConfig {
    /// The ffmpeg executable: a name found in `PATH`, or a path.
    pub ffmpeg_path: String,
    /// Where to stream, stream key included.
    pub url: String,
    /// A file to record the encoded stream to as well.
    pub tee_to_disk: Option<String>,
    /// Picture width in pixels.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// Video frames per second.
    pub fps: u32,
    /// The graph's sample rate in Hz.
    pub sample_rate: u32,
    /// ffmpeg's name for the video encoder.
    pub video_encoder: String,
    /// ffmpeg's name for the audio encoder.
    pub audio_encoder: String,
    /// Video bitrate as ffmpeg writes it (`2500k`).
    pub video_bitrate: String,
    /// Audio bitrate as ffmpeg writes it (`128k`).
    pub audio_bitrate: String,
    /// Seconds between video keyframes.
    pub gop_duration: u32,
    /// Audio frames that may wait for the encoder before new ones drop.
    pub buffer_frames: usize,
    /// Video frames that may wait for the encoder before the oldest drops.
    pub video_queue_frames: usize,
    /// Whether the sink also plays what it streams.
    pub monitor: bool,
    /// Whether the streamed audio is soft-clipped.
    pub soft_clip: bool,
    /// A video file to stream as the picture, looped.
    pub background_video: Option<String>,
}

impl RtmpSinkConfig {
    /// Reads the config of a `module_type`, named in every refusal.
    pub(crate) fn from_json(
        module_type: &str,
        config: &serde_json::Value,
        sample_rate: u32,
    ) -> Result<Self, Refused> {
        let config = &ConfigReader::new(module_type, config);
        let url = text(config, "url")?.ok_or_else(|| refusal(config, "requires config.url"))?;
        let (width, height) = dimensions(config)?;
        Ok(Self {
            ffmpeg_path: text_or(config, "ffmpeg_path", "ffmpeg")?,
            url,
            tee_to_disk: nonempty_text(config, "tee_to_disk")?,
            width,
            height,
            fps: positive(config, &FPS, 30)?,
            sample_rate,
            video_encoder: text_or(config, "video_encoder", "libx264")?,
            audio_encoder: text_or(config, "audio_encoder", "aac")?,
            video_bitrate: bitrate(config, &VIDEO_BITRATE, "2500k")?,
            audio_bitrate: bitrate(config, &AUDIO_BITRATE, "128k")?,
            gop_duration: positive(config, &GOP_DURATION, 2)?,
            buffer_frames: positive(config, &BUFFER_FRAMES, DEFAULT_AUDIO_BUFFER_FRAMES)?,
            video_queue_frames: positive(config, &VIDEO_QUEUE_FRAMES, DEFAULT_VIDEO_QUEUE_FRAMES)?,
            monitor: config.boolean(&MONITOR)?.unwrap_or(false),
            soft_clip: config.boolean(&SOFT_CLIP)?.unwrap_or(true),
            background_video: text(config, "background_video")?,
        })
    }

    pub(super) fn stream_config(&self, constant_video_bitrate: bool) -> FfmpegStreamConfig {
        FfmpegStreamConfig {
            ffmpeg_path: self.ffmpeg_path.clone(),
            url: self.url.clone(),
            tee_to_disk: self.tee_to_disk.clone(),
            width: self.width,
            height: self.height,
            fps: self.fps,
            sample_rate: self.sample_rate,
            video_encoder: self.video_encoder.clone(),
            audio_encoder: self.audio_encoder.clone(),
            video_bitrate: self.video_bitrate.clone(),
            audio_bitrate: self.audio_bitrate.clone(),
            gop_duration: self.gop_duration,
            constant_video_bitrate,
            audio_buffer_frames: self.buffer_frames,
            video_queue_frames: self.video_queue_frames,
        }
    }

    pub(super) fn video_playback_config(&self) -> Option<VideoPlaybackConfig> {
        self.background_video
            .as_ref()
            .map(|path| VideoPlaybackConfig {
                ffmpeg_path: self.ffmpeg_path.clone(),
                path: PathBuf::from(path),
                width: self.width,
                height: self.height,
                fps: self.fps,
                autoplay: true,
                loop_enabled: true,
            })
    }
}

/// `reason`, said of the module type whose config it is.
fn refusal(config: &ConfigReader, reason: impl Display) -> Refused {
    format!("{} {reason}", config.module_type()).into()
}

fn text(config: &ConfigReader, key: &str) -> Result<Option<String>, Refused> {
    match config.get(key) {
        Some(serde_json::Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(refusal(config, format!("config.{key} must be a string"))),
        None => Ok(None),
    }
}

fn text_or(config: &ConfigReader, key: &str, default: &str) -> Result<String, Refused> {
    Ok(text(config, key)?.unwrap_or_else(|| default.to_string()))
}

fn nonempty_text(config: &ConfigReader, key: &str) -> Result<Option<String>, Refused> {
    match text(config, key)? {
        Some(text) if text.trim().is_empty() => {
            Err(refusal(config, format!("config.{key} must not be empty")))
        }
        text => Ok(text),
    }
}

fn positive<T: ConfigInt + Default + PartialEq>(
    config: &ConfigReader,
    key: &ConfigKey,
    default: T,
) -> Result<T, Refused> {
    let value = config.int(key)?.unwrap_or(default);
    if value == T::default() {
        let reason = format!("{} must be greater than zero", key.key);
        return Err(refusal(config, reason));
    }
    Ok(value)
}

fn dimensions(config: &ConfigReader) -> Result<(u32, u32), Refused> {
    let (width, height) = match (config.int(&WIDTH)?, config.int(&HEIGHT)?) {
        (Some(width), Some(height)) => (width, height),
        (None, None) => resolution(config)?,
        _ => {
            let reason = "requires both config.width and config.height, or config.resolution";
            return Err(refusal(config, reason));
        }
    };
    if width == 0 || height == 0 {
        let reason = "width and height must be greater than zero";
        return Err(refusal(config, reason));
    }
    Ok((width, height))
}

/// `config.resolution` as width and height: `1920x1080`.
fn resolution(config: &ConfigReader) -> Result<(u32, u32), Refused> {
    let missing = "requires config.width/config.height or config.resolution";
    let resolution = text(config, "resolution")?.ok_or_else(|| refusal(config, missing))?;
    resolution
        .split_once(['x', 'X'])
        .and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)))
        .ok_or_else(|| refusal(config, "resolution must look like 1920x1080"))
}

/// A bitrate as text (`"2500k"`) or as whole kbps.
fn bitrate(config: &ConfigReader, key: &ConfigKey, default: &str) -> Result<String, Refused> {
    match config.get(key.key) {
        Some(serde_json::Value::String(text)) => Ok(text.clone()),
        Some(serde_json::Value::Number(_)) | None => Ok(config
            .int::<u64>(key)?
            .map_or_else(|| default.to_string(), |kbps| format!("{kbps}k"))),
        Some(_) => {
            let reason = format!("config.{} must be a string or integer kbps", key.key);
            Err(refusal(config, reason))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(config: &serde_json::Value) -> Result<RtmpSinkConfig, Refused> {
        RtmpSinkConfig::from_json("rtmp_sink", config, 48_000)
    }

    fn minimal_config() -> serde_json::Value {
        json!({
            "url": "rtmp://example.test/live/fugue",
            "width": 640,
            "height": 360
        })
    }

    #[test]
    fn parses_defaults() {
        let config = read(&minimal_config()).unwrap();

        assert_eq!(config.ffmpeg_path, "ffmpeg");
        assert_eq!(config.url, "rtmp://example.test/live/fugue");
        assert_eq!(config.tee_to_disk, None);
        assert_eq!(config.width, 640);
        assert_eq!(config.height, 360);
        assert_eq!(config.fps, 30);
        assert_eq!(config.sample_rate, 48_000);
        assert_eq!(config.video_encoder, "libx264");
        assert_eq!(config.audio_encoder, "aac");
        assert_eq!(config.video_bitrate, "2500k");
        assert_eq!(config.audio_bitrate, "128k");
        assert_eq!(config.gop_duration, 2);
        assert_eq!(config.buffer_frames, DEFAULT_AUDIO_BUFFER_FRAMES);
        assert_eq!(config.video_queue_frames, DEFAULT_VIDEO_QUEUE_FRAMES);
        assert!(!config.monitor);
        assert!(config.soft_clip);
        assert_eq!(config.background_video, None);
    }

    #[test]
    fn resolution_and_bare_kbps_are_read() {
        let config = read(&json!({
            "url": "rtmp://example.test/live/fugue",
            "resolution": "1920x1080",
            "video_bitrate": 4500,
            "audio_bitrate": 128,
            "fps": 60,
            "background_video": "./loop.mp4",
            "tee_to_disk": "./broadcast.mkv"
        }))
        .unwrap();

        assert_eq!(config.width, 1920);
        assert_eq!(config.height, 1080);
        assert_eq!(config.video_bitrate, "4500k");
        assert_eq!(config.audio_bitrate, "128k");
        assert_eq!(config.fps, 60);
        assert_eq!(config.background_video.as_deref(), Some("./loop.mp4"));
        assert_eq!(config.tee_to_disk.as_deref(), Some("./broadcast.mkv"));
    }

    #[test]
    fn a_refused_value_names_the_module_type_and_the_key() {
        let cases = [
            (json!({ "url": null }), "requires config.url"),
            (json!({ "width": 0 }), "width and height must be greater"),
            (json!({ "width": null }), "requires both config.width and"),
            (
                json!({ "width": null, "height": null }),
                "requires config.width/config.height or config.resolution",
            ),
            (
                json!({ "width": null, "height": null, "resolution": "nope" }),
                "resolution must look like 1920x1080",
            ),
            (json!({ "fps": 0 }), "fps must be greater than zero"),
            (json!({ "gop_duration": 0 }), "gop_duration must be greater"),
            (json!({ "buffer_frames": 0 }), "buffer_frames must be"),
            (
                json!({ "video_queue_frames": 0 }),
                "video_queue_frames must",
            ),
            (
                json!({ "audio_bitrate": true }),
                "config.audio_bitrate must",
            ),
            (
                json!({ "background_video": 1 }),
                "config.background_video must",
            ),
            (
                json!({ "video_encoder": 264 }),
                "config.video_encoder must be a",
            ),
            (
                json!({ "tee_to_disk": "  " }),
                "config.tee_to_disk must not be",
            ),
            (
                json!({ "monitor": "on" }),
                "config 'monitor' expects true or",
            ),
            (
                json!({ "soft_clip": 1 }),
                "config 'soft_clip' expects true or",
            ),
        ];
        for (changes, reason) in cases {
            let mut config = minimal_config();
            for (key, value) in changes.as_object().unwrap() {
                config[key] = value.clone();
            }
            for module_type in ["rtmp_sink", "youtube_sink"] {
                let error = RtmpSinkConfig::from_json(module_type, &config, 48_000)
                    .unwrap_err()
                    .to_string();
                let expected = format!("{module_type} {reason}");
                assert!(error.starts_with(&expected), "{error}");
            }
        }
    }

    #[test]
    fn numbers_read_whole_floats_and_are_refused_by_name() {
        let mut config = minimal_config();
        config["fps"] = json!(60.0);
        config["video_bitrate"] = json!(4500.0);
        config["audio_bitrate"] = json!("96k");
        let parsed = read(&config).unwrap();
        assert_eq!(parsed.fps, 60);
        assert_eq!(parsed.video_bitrate, "4500k");
        assert_eq!(parsed.audio_bitrate, "96k");

        for (key, value) in [("width", json!(640.5)), ("audio_bitrate", json!(128.5))] {
            let mut config = minimal_config();
            config[key] = value;
            let error = read(&config).unwrap_err();
            let expected = format!("rtmp_sink config '{key}' expects a whole number");
            assert!(error.to_string().starts_with(&expected), "{error}");
        }
    }
}
