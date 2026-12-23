//! The configs the catalog exercises each registered module type with.

use crate::module_config::tests::registry::{base_config, eight_frame_wav};
use crate::ModuleRegistry;

/// The configs each registered type is exercised with.
pub(super) fn configs(registry: &ModuleRegistry) -> Vec<(String, serde_json::Value)> {
    let mut configs = Vec::new();
    for type_id in registry.types() {
        let config = match type_id {
            "wasm_module" => wasm_config(),
            // A live sink writes its file: keep it out of the source tree.
            "audio_file_sink" => serde_json::json!({ "path": scratch().join("sink.wav") }),
            // A stand-in ffmpeg and a local destination: no real encoder,
            // no network.
            "rtmp_sink" | "youtube_sink" => {
                let mut config = base_config(type_id);
                config["ffmpeg_path"] = serde_json::json!(fake_ffmpeg());
                if type_id == "youtube_sink" {
                    config["server_url"] = serde_json::json!("rtmps://127.0.0.1:9/live2");
                } else {
                    config["url"] = serde_json::json!("rtmp://127.0.0.1:9/live");
                }
                config
            }
            // Its controls are its samples' slots.
            "sample_kit" => serde_json::json!({
                "samples": [{ "key": 36, "asset": eight_frame_wav() }]
            }),
            _ => base_config(type_id),
        };
        if type_id == "delay" {
            // Chunks longer than a sample.
            configs.push((
                type_id.to_string(),
                serde_json::json!({ "min_time": 0.001 }),
            ));
        }
        if type_id == "curve" {
            // The pitch axis reads a frequency through a logarithm.
            let pitch = serde_json::json!({ "axis": "pitch", "points": [[36, 0], [96, 1]] });
            configs.push((type_id.to_string(), pitch));
        }
        if type_id == "divisi" {
            // Notes go to the voice last given their pitch.
            let reuse = serde_json::json!({ "voice_count": 4, "reuse_pitch": true });
            configs.push((type_id.to_string(), reuse));
        }
        if type_id == "sample_slicer" {
            // Its controls exist only in elastic mode.
            let mut elastic = config.clone();
            elastic["mode"] = serde_json::json!("elastic");
            configs.push((type_id.to_string(), elastic));
        }
        configs.push((type_id.to_string(), config));
    }
    configs
}

/// A directory for files the exercised modules write, kept for the test
/// process.
fn scratch() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| tempfile::tempdir().unwrap()).path()
}

/// An ffmpeg that answers the probe and exits at once, so a streaming
/// sink's workers start and wind down without an encoder or a network.
///
/// Outside Windows this is `true`, which takes any arguments and exits 0,
/// rather than a script written here: tests run in parallel, so a child
/// another test is forking can inherit the script's write handle, and Linux
/// then refuses to run the script ("Text file busy").
fn fake_ffmpeg() -> &'static std::path::Path {
    #[cfg(not(windows))]
    return std::path::Path::new("true");
    #[cfg(windows)]
    {
        static PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        PATH.get_or_init(|| {
            let path = scratch().join("ffmpeg.cmd");
            std::fs::write(&path, "@exit /b 0\r\n").unwrap();
            path
        })
    }
}

#[cfg(all(feature = "plugins", not(target_arch = "wasm32")))]
fn wasm_config() -> serde_json::Value {
    serde_json::json!({ "manifest": crate::plugins::wasm::fixture::manifest_path() })
}

#[cfg(not(all(feature = "plugins", not(target_arch = "wasm32"))))]
fn wasm_config() -> serde_json::Value {
    unreachable!("wasm_module is registered only with plugins")
}
