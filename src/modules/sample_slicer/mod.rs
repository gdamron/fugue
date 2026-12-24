//! Indexed slice playback for loops, breakbeats, and stem packs.
//!
//! `sample_slicer` loads one audio file and a set of frame-addressed slices.
//! A rising edge on `play` latches the zero-based `slice` input and plays
//! that region through its exclusive end. Triggering again restarts playback
//! immediately at the newly selected slice.
//!
//! Slice points may be supplied directly in module config:
//!
//! ```json
//! {
//!   "asset": { "path": "./break.wav" },
//!   "slices": [
//!     { "start_frames": 0, "end_frames": 22050, "name": "kick" },
//!     { "start_frames": 22050, "end_frames": 44100, "name": "snare" }
//!   ]
//! }
//! ```
//!
//! When `slices` is omitted and the asset belongs to an installed
//! `sample-pack`, the matching file entry in that pack's manifest supplies
//! them. Frame addresses are always interpreted in the source file's sample
//! rate and scaled once at load time to the engine rate.
//!
//! With `mode: "elastic"` in config, slices play through the shared WSOLA
//! reader and the module gains a control surface with independent
//! `time_ratio` (speed) and `pitch_ratio` (pitch) controls, so slices can
//! be tempo-fit without chipmunking. Under a `time_ratio` a slice occupies
//! a scaled number of output frames, and `end` still fires when
//! the end of the *source* region is reached.
//!
//! # Inputs
//! - `play`: Rising edges start or retrigger the selected slice.
//! - `slice`: Zero-based slice index, rounded to the nearest integer.
//!
//! # Outputs
//! - `audio_left`, `audio_right`: Stereo sample playback.
//! - `start`: One-sample pulse when valid slice playback starts.
//! - `end`: One-sample pulse on the last frame of a slice.

use std::sync::Arc;

use crate::control_request::{
    local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable, Refusal,
    RtValue,
};
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{ConfigKey, ConfigReader};
use crate::pkg::SampleSlice;
use crate::traits::ControlMeta;
use crate::Module;

use super::sample_loading::asset_from_config;
use super::sample_loading::elastic::{ElasticReader, MIN_RATIO};
use super::sample_loading::{elastic_mode_from_config, load_sample_source, SampleData};

use self::controls::{PITCH_RATIO, TABLE, TIME_RATIO};
use super::ports::{rises, InputPorts, OutputPorts};

mod controls;
mod rest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SliceRange {
    start: usize,
    end: usize,
}

/// Factory for the built-in `sample_slicer` module.
pub struct SampleSlicerFactory;

const TYPE_ID: &str = "sample_slicer";
const INPUTS: [&str; 2] = ["play", "slice"];
const PLAY_IN: usize = 0;
const SLICE_IN: usize = 1;
const OUTPUTS: [&str; 4] = ["audio_left", "audio_right", "start", "end"];
const SLICE: ConfigKey = ConfigKey::int::<usize>("slice");

impl ModuleFactory for SampleSlicerFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const {
            &[
                SLICE,
                ConfigKey::json("asset"),
                ConfigKey::json("slices"),
                ConfigKey::text("mode"),
            ]
        }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let source = asset_from_config(config)?.ok_or("sample_slicer config requires 'asset'")?;
        let (resolved_source, sample) = load_sample_source(&source, sample_rate)?;

        let slices = match config.get("slices") {
            Some(value) => serde_json::from_value::<Vec<SampleSlice>>(value.clone())
                .map_err(|err| format!("sample_slicer: invalid slices: {}", err))?,
            None => slices_from_sample_pack(&resolved_source)?,
        };
        let ranges = resolve_ranges(&slices, &sample)?;
        let initial_slice = ConfigReader::new(TYPE_ID, config)
            .int::<usize>(&SLICE)?
            .unwrap_or(0);
        if initial_slice >= ranges.len() {
            return Err(format!(
                "sample_slicer: initial slice {} is out of range for {} slices",
                initial_slice,
                ranges.len()
            )
            .into());
        }

        let elastic = elastic_mode_from_config("sample_slicer", config)?;
        let (voice, control_surface) = if elastic {
            // Analysis is computed here, off the audio thread, and cached on
            // the (process-cached) buffer for every module sharing it.
            sample.elastic_analysis();
            let cells = Arc::new(ControlCells::new(controls::defaults()));
            let surface = DeclaredSurface::new(TABLE.clone(), cells.clone());
            let voice = ElasticVoice {
                reader: ElasticReader::new(sample_rate),
                time_ratio: 1.0,
                pitch_ratio: 1.0,
                cells,
                start: 0.0,
                end: 0.0,
            };
            (
                Some(voice),
                Some(Arc::new(surface) as Arc<dyn crate::ControlSurface + Send + Sync>),
            )
        } else {
            (None, None)
        };

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(SampleSlicer::new(
                sample,
                ranges,
                initial_slice,
                voice,
            ))),
            handles: Vec::new(),
            control_surface,
            sink: None,
        })
    }

    fn input_ports(&self) -> Option<&'static [&'static str]> {
        Some(&INPUTS)
    }

    fn output_ports(&self) -> Option<&'static [&'static str]> {
        Some(&OUTPUTS)
    }
}

/// One elastic playback voice: the WSOLA reader plus the live ratios
/// (applied on the thread running the module) and the active slice region
/// in source frames.
struct ElasticVoice {
    reader: ElasticReader,
    time_ratio: f32,
    pitch_ratio: f32,
    cells: Arc<ControlCells>,
    start: f64,
    end: f64,
}

/// Allocation-free, lock-free indexed slice player.
pub struct SampleSlicer {
    sample: Arc<SampleData>,
    slices: Vec<SliceRange>,
    inputs: InputPorts<{ INPUTS.len() }>,
    outputs: OutputPorts<{ OUTPUTS.len() }>,
    position: usize,
    active_end: usize,
    /// Present iff the module was built in elastic mode.
    elastic: Option<ElasticVoice>,
    playing: bool,
    last_play: f32,
    /// The last frame of the last block, which a rest holds.
    last_frame: usize,
}

impl SampleSlicer {
    fn new(
        sample: Arc<SampleData>,
        slices: Vec<SliceRange>,
        initial_slice: usize,
        elastic: Option<ElasticVoice>,
    ) -> Self {
        // Unpatched, the slice input keeps selecting the configured slice.
        let mut inputs = InputPorts::new();
        inputs.block_mut(SLICE_IN).fill(initial_slice as f32);
        Self {
            sample,
            slices,
            inputs,
            outputs: OutputPorts::new([0.0; OUTPUTS.len()]),
            position: 0,
            active_end: 0,
            elastic,
            playing: false,
            last_play: 0.0,
            last_frame: 0,
        }
    }

    /// Starts the slice nearest `slice`, returning whether there is one.
    #[inline]
    fn trigger_slice(&mut self, slice: f32) -> bool {
        let index = slice.max(0.0).round() as usize;
        let Some(range) = self.slices.get(index).copied() else {
            self.playing = false;
            return false;
        };
        if let Some(voice) = self.elastic.as_mut() {
            voice.start = range.start as f64;
            voice.end = range.end as f64;
            if self.playing {
                // Retrigger while audible: crossfade out of the old audio
                // instead of cutting.
                voice.reader.reset_crossfade(voice.start);
            } else {
                voice.reader.reset(voice.start);
            }
        }
        self.position = range.start;
        self.active_end = range.end;
        self.playing = true;
        true
    }
}

impl Module for SampleSlicer {
    fn name(&self) -> &str {
        "SampleSlicer"
    }

    fn process(&mut self, frames: usize) -> bool {
        for i in 0..frames {
            let play = self.inputs.at(PLAY_IN, i);
            let rising = rises(play, self.last_play);
            let mut start_gate = 0.0;
            let mut end_gate = 0.0;

            if rising && self.trigger_slice(self.inputs.at(SLICE_IN, i)) {
                start_gate = 1.0;
            }

            let (left, right) = if self.playing {
                if let Some(voice) = self.elastic.as_mut() {
                    let time = voice.time_ratio;
                    let pitch = voice.pitch_ratio;
                    let mut frame = (0.0, 0.0);
                    if let Some(analysis) = self.sample.cached_elastic_analysis() {
                        if let Some(value) = voice.reader.next(
                            &self.sample,
                            analysis,
                            voice.start,
                            voice.end,
                            time,
                            pitch,
                        ) {
                            frame = value;
                        }
                    }
                    // The nominal head advances by time_ratio per output
                    // frame, so the gate fires when the *source* region end
                    // is reached and a slice occupies len/time_ratio frames.
                    if voice.reader.source_position() >= voice.end {
                        self.playing = false;
                        end_gate = 1.0;
                    }
                    frame
                } else {
                    let frame = self.sample.sample_at(self.position as f64);
                    self.position += 1;
                    if self.position >= self.active_end {
                        self.playing = false;
                        end_gate = 1.0;
                    }
                    frame
                }
            } else {
                (0.0, 0.0)
            };

            self.outputs.set(i, [left, right, start_gate, end_gate]);
            self.last_play = play;
        }
        if frames > 0 {
            self.last_frame = frames - 1;
        }
        true
    }

    fn skip(&self, _inputs: &dyn crate::InputBounds) -> crate::Skip {
        self.rest_skip()
    }

    fn silent_while(&self, _output: usize) -> Option<crate::Ports> {
        self.rest_silent_while()
    }

    fn inputs(&self) -> &[&str] {
        &INPUTS
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        // `slice` selects a slice rather than sets a value.
        (index != SLICE_IN).then_some(0.0)
    }

    fn outputs(&self) -> &[&str] {
        &OUTPUTS
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        self.inputs.block_mut(index)
    }

    fn output_block(&self, index: usize) -> &[f32] {
        self.outputs.block(index)
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        self.inputs.set(&INPUTS, port, value)
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(&OUTPUTS, port)
    }

    /// The ratios exist only in elastic mode.
    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        self.elastic.as_ref().map(|voice| (&TABLE, &*voice.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        let (Some(voice), RtValue::F32(ratio)) = (self.elastic.as_mut(), value) else {
            return Err(Refusal::Unsupported);
        };
        let field = match control {
            TIME_RATIO => &mut voice.time_ratio,
            PITCH_RATIO => &mut voice.pitch_ratio,
            _ => return Err(Refusal::Unsupported),
        };
        *field = ratio.max(MIN_RATIO);
        Ok(RtValue::F32(*field))
    }

    fn controls(&self) -> Vec<ControlMeta> {
        local_controls(self)
    }

    fn get_control(&self, key: &str) -> Result<f32, String> {
        self.require_elastic(key)?;
        local_get(self, key)
    }

    fn set_control(&mut self, key: &str, value: f32) -> Result<(), String> {
        self.require_elastic(key)?;
        local_set(self, key, value)
    }
}

impl SampleSlicer {
    /// Refuses a ratio control with the reason it is missing: only
    /// `mode: "elastic"` has them.
    fn require_elastic(&self, key: &str) -> Result<(), String> {
        let ratio = matches!(key, "time_ratio" | "pitch_ratio");
        if ratio && self.elastic.is_none() {
            return Err(format!(
                "sample_slicer has no '{key}' control unless built with mode \"elastic\""
            ));
        }
        Ok(())
    }
}

fn resolve_ranges(slices: &[SampleSlice], sample: &SampleData) -> Result<Vec<SliceRange>, String> {
    if slices.is_empty() {
        return Err("sample_slicer: at least one slice is required".to_string());
    }

    let mut ranges = Vec::with_capacity(slices.len());
    for (index, slice) in slices.iter().enumerate() {
        if slice.end_frames <= slice.start_frames {
            return Err(format!(
                "sample_slicer: slice {} end_frames must exceed start_frames",
                index
            ));
        }
        let start = sample.scaled_frame(slice.start_frames)?;
        let end = sample.scaled_frame(slice.end_frames)?;
        if end <= start {
            return Err(format!(
                "sample_slicer: slice {} collapses after sample-rate conversion",
                index
            ));
        }
        if end > sample.len() {
            return Err(format!(
                "sample_slicer: slice {} ends at frame {}, beyond sample length {}",
                index,
                slice.end_frames,
                sample.len()
            ));
        }
        ranges.push(SliceRange { start, end });
    }
    Ok(ranges)
}

/// A file of the package a sample lies in, read once and checked against a
/// governing lockfile (see [`crate::pkg::lock::check_bytes`]): a frozen
/// session slices only by the sidecar it verified.
#[cfg(not(target_arch = "wasm32"))]
fn read_package_file(path: &std::path::Path) -> Result<String, String> {
    let bytes = crate::pkg::read_limit::read_document(path).map_err(|err| err.to_string())?;
    crate::pkg::lock::check_bytes(path, &bytes)?;
    String::from_utf8(bytes).map_err(|err| err.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn slices_from_sample_pack(source: &str) -> Result<Vec<SampleSlice>, String> {
    use std::path::{Path, PathBuf};

    if source.starts_with("http://") || source.starts_with("https://") {
        return Err("sample_slicer: remote assets require explicit 'slices'".to_string());
    }

    let authored_path = Path::new(source);
    let asset_path =
        std::fs::canonicalize(authored_path).unwrap_or_else(|_| PathBuf::from(authored_path));
    for root in asset_path.parent().into_iter().flat_map(Path::ancestors) {
        let package_path = root.join("fugue.pkg.json");
        if !package_path.is_file() {
            continue;
        }
        let failed = |path: &Path, err: String| {
            format!("sample_slicer: failed to load {}: {}", path.display(), err)
        };
        let package = read_package_file(&package_path)
            .and_then(|text| crate::pkg::parse_str(&text).map_err(|err| err.to_string()))
            .map_err(|err| failed(&package_path, err))?;
        let crate::pkg::EntrySpec::SamplePack { samples } = package.entry else {
            continue;
        };
        let relative = asset_path.strip_prefix(root).map_err(|_| {
            format!(
                "sample_slicer: asset {} is outside package {}",
                asset_path.display(),
                root.display()
            )
        })?;
        let relative = relative.to_string_lossy().replace('\\', "/");
        let manifest_path = root.join(samples);
        let manifest = read_package_file(&manifest_path)
            .and_then(|text| {
                crate::pkg::parse_sample_pack_str(&text).map_err(|err| err.to_string())
            })
            .map_err(|err| failed(&manifest_path, err))?;
        let file = manifest
            .files
            .iter()
            .find(|file| file.path == relative)
            .ok_or_else(|| {
                format!(
                    "sample_slicer: '{}' is not listed in {}",
                    relative,
                    manifest_path.display()
                )
            })?;
        return Ok(file.slices.clone());
    }

    Err(
        "sample_slicer: config requires 'slices' when the asset is not in a sample-pack"
            .to_string(),
    )
}

#[cfg(target_arch = "wasm32")]
fn slices_from_sample_pack(_source: &str) -> Result<Vec<SampleSlice>, String> {
    Err("sample_slicer: wasm assets require explicit 'slices'".to_string())
}

#[cfg(test)]
mod tests;
