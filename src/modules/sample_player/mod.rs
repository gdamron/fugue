//! Sample player module for audio file playback.
//!
//! Two playback modes, chosen by the `mode` config key:
//! - `"classic"` (default): the fractional read head advances by
//!   `pitch_ratio`, so speed and pitch stay coupled (tape-style).
//! - `"elastic"`: a shared WSOLA reader decouples them; `time_ratio`
//!   controls speed and `pitch_ratio` controls pitch independently.
//!
//! # Inputs
//! - `play`: a rising edge starts the sample from its beginning
//! - `loop`: above 0.5, the sample repeats; patched, it replaces the control
//! - `pitch_ratio`: patched, it replaces the control
//!
//! # Outputs
//! - `audio_left`, `audio_right`: the sample
//! - `start`: 1 for one frame as the sample starts, and as each loop does
//! - `end`: 1 for the frame the sample reaches its end
//!
//! # Controls
//!
//! All declared (see `table`): `asset`, the `play` event (`false` stops),
//! `loop`, `pitch_ratio`, `time_ratio` (elastic mode only) and `playing`,
//! which only reports.
//!
//! # Config
//!
//! `asset`, `mode`, `autoplay` (start as the piece does) and the starting
//! values of `loop`, `pitch_ratio` and `time_ratio`.

use std::sync::Arc;

use crate::control_request::{ControlCells, ControlIndex, ControlTable, Refusal, RtValue};
use crate::factory::{ModuleBuildResult, ModuleFactory};
use crate::invention::declared::DeclaredSurface;
use crate::modules::sample_loading::elastic::{ElasticReader, MIN_RATIO};
use crate::modules::sample_loading::{
    asset_from_config, elastic_mode_from_config, AssetLoader, SampleData,
};
use crate::payload::{Payload, Retired, Shared};
use crate::Module;

use self::table::{ASSET, LOOP, PITCH_RATIO, PLAY, PLAYING, TIME_RATIO};
use super::ports::{rises, InputPorts, OutputPorts};

mod rest;
mod table;

const INPUTS: [&str; 3] = ["play", "loop", "pitch_ratio"];
const PLAY_IN: usize = 0;
const LOOP_IN: usize = 1;
const PITCH_RATIO_IN: usize = 2;
const OUTPUTS: [&str; 4] = ["audio_left", "audio_right", "start", "end"];

/// The `sample_player` type. Building reads and decodes the sample; `mode`
/// decides whether speed and pitch can move apart.
pub struct SamplePlayerFactory;

impl ModuleFactory for SamplePlayerFactory {
    fn type_id(&self) -> &'static str {
        "sample_player"
    }

    fn config_keys(&self) -> &'static [crate::module_config::ConfigKey] {
        use crate::module_config::ConfigKey;
        const {
            &[
                ConfigKey::json("asset"),
                ConfigKey::boolean("autoplay"),
                ConfigKey::boolean("loop"),
                ConfigKey::text("mode"),
            ]
        }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let (player, surface) = build(sample_rate, config)?;
        Ok(ModuleBuildResult::module(player).with_controls(surface))
    }
}

/// A player built from `config`, and its surface.
fn build(
    sample_rate: u32,
    config: &serde_json::Value,
) -> Result<(SamplePlayer, DeclaredSurface), Box<dyn std::error::Error>> {
    let asset = asset_from_config(config)?;
    let elastic = elastic_mode_from_config("sample_player", config)?;
    let loader = AssetLoader::current(sample_rate);
    let table = table::table(elastic);
    let cells = Arc::new(ControlCells::new(table.defaults()));
    let surface = DeclaredSurface::new(table.clone(), cells.clone());
    let sample = match asset.as_deref().filter(|asset| !asset.is_empty()) {
        Some(asset) => {
            let sample = loader.load(asset)?;
            if elastic {
                // Computed here, off the audio thread, which finds it
                // on the sample through a lock-free accessor.
                sample.elastic_analysis();
            }
            Shared::from_arc(sample)
        }
        None => Shared::new(SampleData::empty(sample_rate)),
    };
    surface.show_payload("asset", asset.unwrap_or_default().into());
    // `autoplay` is the authored start state. `play`, the control's
    // own key, is read as the same: a document saved while `play` was a
    // state recorded it there. Where both are given, `play` wins.
    let start = start_from_config(config, "autoplay")?;
    let start = start_from_config(config, "play")?.or(start);
    crate::factory::apply_control_keys(&surface, config, |key| {
        matches!(key, "loop" | "pitch_ratio" | "time_ratio")
    })?;
    let player = SamplePlayer::build(sample_rate, table, cells, sample, start.unwrap_or(false));
    Ok((player, surface.with_context(Arc::new(loader))))
}

/// A start state in config: a boolean, or one spelled as text.
fn start_from_config(config: &serde_json::Value, key: &str) -> Result<Option<bool>, String> {
    match config.get(key) {
        None => Ok(None),
        Some(serde_json::Value::Bool(flag)) => Ok(Some(*flag)),
        Some(serde_json::Value::String(text)) if text.trim() == "true" => Ok(Some(true)),
        Some(serde_json::Value::String(text)) if text.trim() == "false" => Ok(Some(false)),
        Some(other) => Err(format!("config '{key}' must be a boolean, got {other}")),
    }
}

/// Plays one sample, from its start, on a `play` request or a rising
/// `play` gate; once through, or looping.
///
/// Its controls are applied on the thread running it, between blocks, as
/// requests (see `crate::control_request`): `play` is an event, so every
/// start restarts the sample, and `play = false` stops it. Only requests
/// write it; the player reports whether it is playing in `playing`.
pub struct SamplePlayer {
    table: &'static ControlTable,
    cells: Arc<ControlCells>,
    inputs: InputPorts<{ INPUTS.len() }>,
    outputs: OutputPorts<{ OUTPUTS.len() }>,
    sample: Shared<SampleData>,
    position: f64,
    /// Present iff the module was built in elastic mode.
    reader: Option<ElasticReader>,
    playing: bool,
    /// Whether playback is asked for: on with a start, off with a stop or
    /// as a one-shot ends. A sample swapped in starts playing when it is.
    armed: bool,
    loop_enabled: bool,
    pitch_ratio: f32,
    time_ratio: f32,
    last_play_input: f32,
    /// The last frame of the last block, which a rest holds.
    last_frame: usize,
    pending_start_gate: bool,
    /// What `playing` was last published as.
    shown_playing: bool,
}

impl SamplePlayer {
    /// A player holding `sample`, its controls as `cells` hold them, playing
    /// from the start when `start` is set.
    fn build(
        sample_rate: u32,
        table: &'static ControlTable,
        cells: Arc<ControlCells>,
        sample: Shared<SampleData>,
        start: bool,
    ) -> Self {
        let number = |index| match cells.load(index) {
            Some(RtValue::F32(value)) => value.max(MIN_RATIO),
            _ => 1.0,
        };
        let elastic = table.decl(TIME_RATIO).is_some();
        // Connected but not yet written, the pitch ratio changes nothing.
        let mut inputs = InputPorts::new();
        inputs.block_mut(PITCH_RATIO_IN).fill(1.0);
        let mut player = Self {
            table,
            inputs,
            outputs: OutputPorts::new([0.0; OUTPUTS.len()]),
            sample,
            position: 0.0,
            reader: elastic.then(|| ElasticReader::new(sample_rate)),
            playing: false,
            armed: start,
            loop_enabled: matches!(cells.load(LOOP), Some(RtValue::Bool(true))),
            pitch_ratio: number(PITCH_RATIO),
            time_ratio: number(TIME_RATIO),
            last_play_input: 0.0,
            last_frame: 0,
            pending_start_gate: false,
            shown_playing: false,
            cells,
        };
        if start {
            // As a start written before the first block: the sample swapped
            // in plays, and the start restarts it.
            player.playing = player.sample.len() > 0;
            player.restart();
        }
        player.cells.publish(PLAY, RtValue::Bool(start));
        player.publish_playing();
        player
    }

    fn restart(&mut self) {
        let was_audible = self.playing;
        self.position = 0.0;
        self.playing = self.sample.len() > 0;
        self.pending_start_gate = self.playing;
        if let Some(reader) = self.reader.as_mut() {
            if was_audible {
                reader.reset_crossfade(0.0);
            } else {
                reader.reset(0.0);
            }
        }
    }

    /// The sample's frame for frame `i` of the block, and whether it was the
    /// last. The elastic reader takes speed and pitch apart; otherwise the
    /// head moves by `pitch_ratio`. Past the end it loops, or stops at the
    /// start.
    #[inline(always)]
    fn play_frame(&mut self, i: usize) -> ((f32, f32), bool) {
        let patched = self.inputs.patched(PITCH_RATIO_IN, i);
        let pitch = patched.unwrap_or(self.pitch_ratio).max(MIN_RATIO);
        let sample = &*self.sample;
        let len = sample.len() as f64;
        let (frame, position) = match self.reader.as_mut() {
            Some(reader) => {
                let frame = reader.read(sample, 0.0, len, self.time_ratio, pitch);
                (frame, reader.source_position())
            }
            None => {
                let frame = sample.sample_at(self.position);
                self.position += f64::from(pitch);
                (frame, self.position)
            }
        };
        let ended = position >= len;
        if ended {
            let patched = self.inputs.patched(LOOP_IN, i);
            if patched.map_or(self.loop_enabled, |on| on > 0.5) {
                self.pending_start_gate = true;
                match self.reader.as_mut() {
                    Some(reader) => reader.reset_crossfade(0.0),
                    // Keeps the fraction, so loops do not drift.
                    None => self.position %= len,
                }
            } else {
                self.armed = false;
                self.stop();
            }
        }
        (frame, ended)
    }

    fn stop(&mut self) {
        self.playing = false;
        self.position = 0.0;
        self.pending_start_gate = false;
        if let Some(reader) = self.reader.as_mut() {
            reader.reset(0.0);
        }
    }

    /// Publishes whether it is playing. Wait-free.
    fn publish_playing(&mut self) {
        self.shown_playing = self.playing;
        self.cells.publish(PLAYING, RtValue::Bool(self.playing));
    }
}

impl Module for SamplePlayer {
    fn name(&self) -> &str {
        "SamplePlayer"
    }

    fn process(&mut self, frames: usize) -> bool {
        for i in 0..frames {
            let play = self.inputs.at(PLAY_IN, i);
            if rises(play, self.last_play_input) {
                self.restart();
            }
            self.last_play_input = play;

            let start = self.playing && std::mem::take(&mut self.pending_start_gate);
            let ((left, right), end) = if self.playing && self.sample.len() > 0 {
                self.play_frame(i)
            } else {
                ((0.0, 0.0), false)
            };
            let [start_gate, end_gate] = [start, end].map(|high| f32::from(u8::from(high)));
            self.outputs.set(i, [left, right, start_gate, end_gate]);
        }
        if frames > 0 {
            self.last_frame = frames - 1;
        }
        if self.playing != self.shown_playing {
            self.publish_playing();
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

    fn set_input_connected(&mut self, index: usize, connected: bool) {
        self.inputs.set_connected(index, connected);
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        match index {
            // `loop` switches rather than sets.
            LOOP_IN => None,
            // An unpatched `pitch_ratio` gives way to the control.
            PITCH_RATIO_IN => Some(self.pitch_ratio),
            _ => Some(0.0),
        }
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((self.table, &self.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        match (control, value) {
            (PLAY, RtValue::Bool(true)) => {
                self.armed = true;
                self.restart();
                self.publish_playing();
            }
            (PLAY, RtValue::Bool(false)) => {
                self.armed = false;
                self.stop();
                self.publish_playing();
            }
            (LOOP, RtValue::Bool(flag)) => self.loop_enabled = flag,
            (PITCH_RATIO, RtValue::F32(ratio)) => {
                self.pitch_ratio = ratio.max(MIN_RATIO);
                return Ok(RtValue::F32(self.pitch_ratio));
            }
            (TIME_RATIO, RtValue::F32(ratio)) if self.reader.is_some() => {
                self.time_ratio = ratio.max(MIN_RATIO);
                return Ok(RtValue::F32(self.time_ratio));
            }
            _ => return Err(Refusal::Unsupported),
        }
        Ok(value)
    }

    #[allow(private_interfaces)]
    fn apply_payload(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        if control != ASSET {
            return Err((Refusal::Unsupported, payload));
        }
        let sample = match payload.downcast::<SampleData>() {
            Ok(sample) => sample,
            Err(payload) => return Err((Refusal::Invalid, payload)),
        };
        let replaced = std::mem::replace(&mut self.sample, sample);
        // The new sample plays from its start when playback is asked for.
        self.position = 0.0;
        self.playing = self.armed && self.sample.len() > 0;
        self.pending_start_gate = self.playing;
        if let Some(reader) = self.reader.as_mut() {
            reader.reset(0.0);
        }
        self.publish_playing();
        Ok(replaced.into())
    }
}

#[cfg(test)]
mod tests;
