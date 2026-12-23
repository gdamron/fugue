//! The config `rtmp_sink` reads, and `youtube_sink` once it has filled in its
//! own defaults.

use std::fmt::Display;
use std::path::PathBuf;

use crate::module_config::{or_warn, ConfigInt, ConfigKey, ConfigReader};
use crate::streaming::rgba_frame_bytes;
use crate::streaming::video::VideoPlaybackConfig;

type Refused = Box<dyn std::error::Error>;

const URL: ConfigKey = ConfigKey::text("url");
const WIDTH: ConfigKey = ConfigKey::int::<u32>("width");
const HEIGHT: ConfigKey = ConfigKey::int::<u32>("height");
const FPS: ConfigKey = ConfigKey::int::<u32>("fps");
const GOP_DURATION: ConfigKey = ConfigKey::int::<u32>("gop_duration");
const BUFFER_FRAMES: ConfigKey = ConfigKey::int::<usize>("buffer_frames");
const VIDEO_QUEUE_FRAMES: ConfigKey = ConfigKey::int::<usize>("video_queue_frames");
// Whole kbps, or text such as "2500k".
const VIDEO_BITRATE: ConfigKey = ConfigKey::json("video_bitrate");
const AUDIO_BITRATE: ConfigKey = ConfigKey::json("audio_bitrate");
const MONITOR: ConfigKey = ConfigKey::boolean("monitor");
const SOFT_CLIP: ConfigKey = ConfigKey::boolean("soft_clip");
const RESOLUTION: ConfigKey = ConfigKey::text("resolution");
const FFMPEG_PATH: ConfigKey = ConfigKey::text("ffmpeg_path");
const TEE_TO_DISK: ConfigKey = ConfigKey::text("tee_to_disk");
const VIDEO_ENCODER: ConfigKey = ConfigKey::text("video_encoder");
const AUDIO_ENCODER: ConfigKey = ConfigKey::text("audio_encoder");
const BACKGROUND_VIDEO: ConfigKey = ConfigKey::text("background_video");

const DEFAULT_BUFFER_FRAMES: usize = 65_536;
const DEFAULT_VIDEO_QUEUE_FRAMES: usize = 8;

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
    RESOLUTION,
    FFMPEG_PATH,
    TEE_TO_DISK,
    VIDEO_ENCODER,
    AUDIO_ENCODER,
    BACKGROUND_VIDEO,
];

/// The keys of `rtmp_sink`.
pub(super) const RTMP_KEYS: &[ConfigKey; 17] = &with_stream_keys(&[URL]);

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
        // Refused without the value, which may hold the stream key.
        let url = (config.text(&URL)).map_err(|_| refusal(config, "config 'url' expects text"))?;
        let url = url.ok_or_else(|| refusal(config, "requires config.url"))?;
        let (width, height) = dimensions(config)?;
        Ok(Self {
            ffmpeg_path: text_or(config, &FFMPEG_PATH, "ffmpeg"),
            url: url.to_string(),
            tee_to_disk: nonempty_text(config, &TEE_TO_DISK)?,
            width,
            height,
            fps: positive(config, &FPS, 30)?,
            sample_rate,
            video_encoder: text_or(config, &VIDEO_ENCODER, "libx264"),
            audio_encoder: text_or(config, &AUDIO_ENCODER, "aac"),
            video_bitrate: bitrate(config, &VIDEO_BITRATE, "2500k")?,
            audio_bitrate: bitrate(config, &AUDIO_BITRATE, "128k")?,
            gop_duration: positive(config, &GOP_DURATION, 2)?,
            buffer_frames: positive(config, &BUFFER_FRAMES, DEFAULT_BUFFER_FRAMES)?,
            video_queue_frames: positive(config, &VIDEO_QUEUE_FRAMES, DEFAULT_VIDEO_QUEUE_FRAMES)?,
            monitor: or_warn(config.boolean(&MONITOR)).unwrap_or(false),
            soft_clip: or_warn(config.boolean(&SOFT_CLIP)).unwrap_or(true),
            background_video: config.text(&BACKGROUND_VIDEO)?.map(str::to_string),
        })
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

fn text_or(config: &ConfigReader, key: &ConfigKey, default: &str) -> String {
    or_warn(config.text(key)).unwrap_or(default).to_string()
}

fn nonempty_text(config: &ConfigReader, key: &ConfigKey) -> Result<Option<String>, Refused> {
    match config.text(key)? {
        Some(text) if text.trim().is_empty() => {
            let reason = format!("config.{} must not be empty", key.key);
            Err(refusal(config, reason))
        }
        text => Ok(text.map(str::to_string)),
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
    let resolution = or_warn(config.text(&RESOLUTION));
    let (width, height) = match (config.int(&WIDTH)?, config.int(&HEIGHT)?) {
        (Some(width), Some(height)) => (width, height),
        (None, None) => {
            let missing = "requires config.width/config.height or config.resolution";
            let resolution = resolution.ok_or_else(|| refusal(config, missing))?;
            parse_resolution(resolution)
                .ok_or_else(|| refusal(config, "resolution must look like 1920x1080"))?
        }
        _ => {
            let reason = "requires both config.width and config.height, or config.resolution";
            return Err(refusal(config, reason));
        }
    };
    if width == 0 || height == 0 {
        let reason = "width and height must be greater than zero";
        return Err(refusal(config, reason));
    }
    rgba_frame_bytes(width, height).map_err(|reason| refusal(config, reason))?;
    Ok((width, height))
}

/// `1920x1080` as width and height.
fn parse_resolution(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.split_once(['x', 'X'])?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

/// A bitrate as text (`"2500k"`) or as whole kbps.
fn bitrate(config: &ConfigReader, key: &ConfigKey, default: &str) -> Result<String, Refused> {
    match config.get(key.key) {
        Some(serde_json::Value::String(text)) => Ok(text.clone()),
        Some(serde_json::Value::Number(_)) | None => Ok(config
            .int::<u64>(&ConfigKey::int::<u64>(key.key))?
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
    use crate::module_config::ConfigKind;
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
        assert_eq!(config.buffer_frames, DEFAULT_BUFFER_FRAMES);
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
    fn a_bitrate_is_declared_as_the_choice_it_is() {
        for key in [VIDEO_BITRATE, AUDIO_BITRATE] {
            let declared = RTMP_KEYS.iter().find(|known| known.key == key.key);
            assert_eq!(declared.unwrap().kind, ConfigKind::Json);
            let mut config = minimal_config();
            for taken in [json!("2500k"), json!(2500), json!(2500.0)] {
                config[key.key] = taken;
                assert!(read(&config).is_ok());
            }
            for refused in [json!(2500.5), json!(-1), json!(true)] {
                config[key.key] = refused;
                let error = read(&config).unwrap_err().to_string();
                assert!(error.contains(key.key), "{error}");
            }
        }
    }

    #[test]
    fn a_refused_value_names_the_module_type_and_the_key() {
        let cases = [
            (json!({ "url": null }), "requires config.url"),
            (json!({ "width": 0 }), "width and height must be greater"),
            (
                json!({ "width": u32::MAX, "height": u32::MAX }),
                "a 4294967295x4294967295 picture is too large",
            ),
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
                "config 'background_video' expects text",
            ),
            (
                json!({ "tee_to_disk": "  " }),
                "config.tee_to_disk must not be",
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
    fn a_mistyped_url_is_refused_without_its_stream_key() {
        let config = json!({ "url": ["rtmp://example.test/live/secret"] });
        assert_eq!(
            read(&config).unwrap_err().to_string(),
            "rtmp_sink config 'url' expects text"
        );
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
