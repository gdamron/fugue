//! Keymapped pitched-instrument sampler: the gate-shaped counterpart to the
//! trigger-shaped `sample_kit`.
//!
//! Config maps samples to root notes with key ranges (sparse multisampling —
//! sample every few semitones and let neighbouring keys pitch-shift), and
//! optionally to velocity ranges (one recording per dynamic). An incoming
//! note resolves to its containing/nearest zone, derives a pitch ratio from
//! the zone's root, and plays on a pre-allocated polyphonic voice pool keyed
//! by note and zone — so two sounding notes that resolve to the same zone
//! never choke each other, and a key struck again at another dynamic rings
//! beside the first.
//!
//! ```json
//! {
//!   "type": "sample_instrument",
//!   "config": {
//!     "voice_count": 8,
//!     "release": 0.25,
//!     "zones": [
//!       { "root_note": 48, "key_range": [36, 53], "asset": "fugue.keys.grand@1.0.0:c3.wav" },
//!       { "root_note": 60, "key_range": [54, 65], "asset": "fugue.keys.grand@1.0.0:c4.wav",
//!         "loop": { "start_frames": 22050, "end_frames": 66150, "crossfade_frames": 2205 } },
//!       { "root_note": 72, "key_range": [66, 84], "asset": "fugue.keys.grand@1.0.0:c5.wav", "level": 0.9 }
//!     ]
//!   }
//! }
//! ```
//!
//! # Zone fields
//!
//! - `root_note` (required): the MIDI note the sample was recorded at.
//! - `key_range`: `[low, high]` MIDI notes the zone covers; without one,
//!   only its root.
//! - `velocity_range`: `[low, high]`, each from 0 to 1, the strikes the
//!   zone covers; without one, every velocity. Zones on the same keys
//!   with different ranges are dynamics: a note plays the zone whose
//!   range holds its velocity, the higher zone on a shared boundary, and
//!   the nearest range when none holds it. A sounding note keeps the
//!   recording it started with: a key struck again that lands on the same
//!   zone retriggers that zone's voice, and one that lands on another zone
//!   gets its own voice. Matching loudness across dynamics is the
//!   zones' `level`s.
//! - `asset` (required), `level` (default 1), `loop`: the sample, its
//!   level and its sustain loop.
//!
//! ```json
//! "zones": [
//!   { "root_note": 60, "key_range": [58, 62], "velocity_range": [0, 0.5], "asset": "c4-soft.wav" },
//!   { "root_note": 60, "key_range": [58, 62], "velocity_range": [0.5, 1], "asset": "c4-loud.wav" }
//! ]
//! ```
//!
//! # Loading
//!
//! `loading` says when the recordings load: `"all"` (the default) loads
//! every zone's as the instrument is built; `"as_needed"` builds every zone
//! pending and lets the piece load only those its notes can reach before it
//! starts (see `loading` and `crate::invention::sample_loading`). A missing
//! recording refuses the instrument either way. A development may expose
//! it, for each instance to set; it is read as the instrument is built.
//!
//! # Gate semantics
//!
//! A note starts on a `gate` rising edge — the `frequency` and `velocity`
//! inputs are latched at that instant — and releases on the falling edge.
//! The three inputs mirror a `divisi` voice trio (`frequency.N` / `gate.N` /
//! `velocity.N`), so divisi can fan a line across several instances, while a
//! single instance still absorbs overlapping release tails on its own pool.
//!
//! # Sustain looping
//!
//! A zone may declare loop points (in the source file's frames) so a short
//! sample holds a long note: while the gate is high the read head wraps the
//! loop (with an optional crossfade for un-authored loop points); on gate
//! fall the voice fades over the `release` time and exits the loop into
//! the rest of the sample once that rest can hold what is left of the
//! fade. A release longer than the tail keeps wrapping until it can, so
//! the sample never ends under a fade still sounding.
//!
//! # Pitch shift
//!
//! Resampling-style (coupled pitch/speed) via the shared cubic kernel in
//! `sample_loading` — the fractional read head advances by
//! `frequency / root_frequency` per frame. The elastic (time-preserving)
//! reader can replace this once uniform note durations across the keymap
//! are needed.
//!
//! # Controls
//!
//! All declared (see `controls`): `release`, the `note_on` / `note_off`
//! events, per zone `root_note.N` (fixed), `asset.N` and `level.N`, and
//! `loading` (`all` or `as_needed`, read at build; see `loading`). A
//! note written by a control thread is a request, applied at a block
//! boundary in the order sent; a scheduler's notes are queued, every one
//! kept, so a chord at one step plays whole (see `controls`).
//!
//! # Inputs
//! - `frequency`: Note pitch in Hz, latched at note-on
//! - `gate`: Note gate; rising edge starts, falling edge releases
//! - `velocity`: Note level, latched at note-on (1.0 when unconnected)
//! - `pedal`: Damper pedal; above 0, a key that comes up stays held until
//!   the pedal comes up (see `notes`)
//!
//! # Outputs
//! - `audio_left`, `audio_right`: Stereo mix of the voice pool

use std::sync::Arc;

use crate::control_request::{
    local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable, Refusal,
    RtValue,
};
use crate::dsp::{declick_step, LinearRamp};
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::module_config::ConfigKey;
use crate::modules::mixer::gain_ramp_frames;
use crate::music::Note;
use crate::payload::{Payload, Retired, Shared};
use crate::{ControlMeta, Module};

pub use self::controls::{LoopSpec, ZoneSpec};
pub use self::voice::MAX_VOICES;

use self::config::parse_config;
use self::controls::{control_at, index_of, midi_note, InstrumentControl, ZoneAudio};
use self::controls::{held_release, RELEASE_RANGE};
use self::voice::{note_from_freq, Voice, ZoneRuntime};

mod config;
mod controls;
mod inputs;
pub(crate) mod loading;
mod notes;
mod outputs;
mod rest;
mod velocity;
mod voice;

const DEFAULT_VOICE_COUNT: usize = 8;
const DEFAULT_RELEASE: f32 = 0.1;

pub struct SampleInstrumentFactory;

const TYPE_ID: &str = "sample_instrument";
const VOICE_COUNT: ConfigKey = ConfigKey::integer("voice_count", 1, MAX_VOICES as i128);
const RELEASE: ConfigKey = ConfigKey::float("release");

impl ModuleFactory for SampleInstrumentFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const {
            &[
                VOICE_COUNT,
                RELEASE,
                ConfigKey::json("zones"),
                ConfigKey::text("loading"),
            ]
        }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        build(sample_rate, config, false)
    }

    /// Built to describe or validate, it loads no recording: every zone is
    /// pending, a missing recording still refuses it, and nothing plays.
    fn build_for_inspection(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        build(sample_rate, config, true)
    }
}

/// Builds an instrument from `config`; `inspecting`, it loads nothing.
fn build(
    sample_rate: u32,
    config: &serde_json::Value,
    inspecting: bool,
) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
    let parsed = parse_config(config)?;
    let specs = parsed.specs;
    // A planning copy notes where every instrument's notes reach, and
    // loads none (see `crate::invention::sample_loading`).
    let as_needed = parsed.loading == loading::Loading::AsNeeded
        || crate::invention::sample_loading::planning();
    let pending = as_needed || inspecting;
    let built = controls::build(sample_rate, parsed.release, &specs, parsed.loading, pending)?;
    // A recorded `level.N` write is later than the zone's authored
    // level, so it wins; a `root_note.N` is refused, as a live write is.
    crate::factory::apply_control_keys(&built.surface, config, |key| {
        key.starts_with("level.") || key.starts_with("root_note.")
    })?;
    let mut instrument = SampleInstrument::new(
        built.table,
        built.cells,
        &specs,
        built.audio,
        parsed.voices,
        sample_rate,
    );
    if as_needed && !inspecting {
        let loads = instrument.loading_as_needed(&specs, sample_rate);
        // What it loads is decided where it is built (see
        // `crate::invention::sample_loading`).
        crate::invention::sample_loading::register(loads)?;
    }

    Ok(ModuleBuildResult {
        module: GraphModule::Module(Box::new(instrument)),
        handles: Vec::new(),
        control_surface: Some(Arc::new(built.surface)),
        sink: None,
    })
}

pub struct SampleInstrument {
    table: ControlTable,
    cells: Arc<ControlCells>,
    inputs: inputs::SampleInstrumentInputs,
    outputs: outputs::SampleInstrumentOutputs,
    zones: Vec<ZoneRuntime>,
    voices: Vec<Voice>,
    /// Zone levels as the mix plays them on this frame, so a note stealing
    /// a voice fades the old note out at the level it was sounding at.
    levels: Vec<f32>,
    /// Zone levels gliding to each write while the zone sounds, as a
    /// mixer's fader does: a level that stepped mid-note would click.
    level_ramps: Vec<LinearRamp>,
    /// The zones whose level glides while they sound, each once. Bounded
    /// by the voice count once silent zones are dropped, as only a sounding
    /// zone glides; preallocated.
    gliding: Vec<usize>,
    /// Release fade, in seconds; 0 stops a note at once, along the declick.
    release: f32,
    /// Whether a note off written since the last block waits for its
    /// release fade (see [`Module::finish_events`]).
    releasing: bool,
    /// Whether any voice is `fresh`.
    fresh_notes: bool,
    /// Allocation ordinal handed to the next note-on (steal-oldest order).
    next_started: u64,
    sample_rate: f32,
    /// Per-frame progress of the declick (a stolen voice's fade, and a
    /// release of 0), fixed at build.
    declick_step: f32,
    last_gate: f32,
    /// Whether the damper pedal was down on the last sample rendered.
    pedal_down: bool,
    /// What an `"as_needed"` instrument shares with its runtime: the zones
    /// notes reach and the notes that met a zone still pending; `None` for
    /// one that loads all.
    loading: Option<Arc<loading::LoadingState>>,
    /// Which zones still wait for their recording; empty when all load.
    pending: Vec<bool>,
    /// Where the recordings of zones still pending arrive.
    fills: Option<loading::Fills>,
    /// Whether a note the pedal holds may still sound, to release as the
    /// pedal comes up.
    pedal_holds: bool,
}

impl SampleInstrument {
    fn new(
        table: ControlTable,
        cells: Arc<ControlCells>,
        specs: &[ZoneSpec],
        audio: Vec<Shared<ZoneAudio>>,
        voices: usize,
        sample_rate: u32,
    ) -> Self {
        // A note_on request, applied on the audio thread, reads a frequency.
        crate::music::force_frequencies();
        let zone_count = audio.len();
        let zones = (audio.into_iter().zip(specs))
            .map(|(audio, spec)| ZoneRuntime {
                audio,
                key_low: spec.key_low,
                key_high: spec.key_high,
                velocity: spec.velocity,
                root_note: spec.root_note,
                root_freq: Note::new(spec.root_note).frequency(),
            })
            .collect();

        // From the cells, so a level recorded in the config holds from the
        // first frame, including a steal fade from a first-block note; a
        // write made before the build is applied as the instrument binds.
        let number = |control, default| match cells.load(index_of(control, zone_count)) {
            Some(RtValue::F32(value)) => value,
            _ => default,
        };
        let levels: Vec<f32> = (0..zone_count)
            .map(|zone| number(InstrumentControl::Level(zone), 1.0))
            .collect();
        let release = number(InstrumentControl::Release, DEFAULT_RELEASE);
        let glide = gain_ramp_frames(sample_rate);
        Self {
            table,
            cells,
            inputs: inputs::SampleInstrumentInputs::new(),
            outputs: outputs::SampleInstrumentOutputs::new(),
            zones,
            voices: (0..voices.clamp(1, MAX_VOICES))
                .map(|_| Voice::new())
                .collect(),
            level_ramps: levels
                .iter()
                .map(|&level| LinearRamp::new(level, glide))
                .collect(),
            levels,
            gliding: Vec::with_capacity(MAX_VOICES),
            release,
            releasing: false,
            fresh_notes: false,
            next_started: 0,
            sample_rate: sample_rate as f32,
            declick_step: declick_step(sample_rate as f32),
            last_gate: 0.0,
            pedal_down: false,
            pedal_holds: false,
            loading: None,
            pending: Vec::new(),
            fills: None,
        }
    }

    /// Whether a voice plays zone `zone`. A stolen note's crossfade tail
    /// keeps the level it had, so only active voices count.
    fn sounds(&self, zone: usize) -> bool {
        self.voices
            .iter()
            .any(|voice| voice.active && voice.zone == zone)
    }

    /// Moves zone `zone`'s level to `level`: a glide while the zone
    /// sounds, at once while it is silent, as nothing heard would step.
    fn set_level(&mut self, zone: usize, level: f32) {
        self.level_ramps[zone].set_target(level);
        if !self.sounds(zone) {
            self.settle_level(zone);
            return;
        }
        if self.gliding.contains(&zone) {
            return;
        }
        if self.gliding.len() == self.gliding.capacity() {
            self.drop_silent_glides();
        }
        // Once silent zones are dropped, each entry has a voice of its own,
        // so the list has room: a sounding zone never steps for want of it.
        if self.gliding.len() < self.gliding.capacity() {
            self.gliding.push(zone);
        } else {
            self.settle_level(zone);
        }
    }

    /// Lands every listed zone that no longer sounds on its target, and
    /// drops it: notes stolen between renders can leave such entries.
    fn drop_silent_glides(&mut self) {
        let mut i = 0;
        while i < self.gliding.len() {
            let zone = self.gliding[i];
            if self.sounds(zone) {
                i += 1;
            } else {
                self.settle_level(zone);
                self.gliding.swap_remove(i);
            }
        }
    }

    /// Ends zone `zone`'s glide at its target.
    fn settle_level(&mut self, zone: usize) {
        let ramp = &mut self.level_ramps[zone];
        ramp.settle();
        self.levels[zone] = ramp.value();
    }

    /// The gliding zones' levels for the next frame. A zone that fell
    /// silent mid-glide lands on its target, so its next note starts there.
    #[inline]
    fn next_levels(&mut self) {
        let mut i = 0;
        while i < self.gliding.len() {
            let zone = self.gliding[i];
            if self.sounds(zone) {
                self.levels[zone] = self.level_ramps[zone].next_value();
            } else {
                self.settle_level(zone);
            }
            if self.level_ramps[zone].is_gliding() {
                i += 1;
            } else {
                self.gliding.swap_remove(i);
            }
        }
    }

    /// Starts every zone pending, to load as its runtime decides, and
    /// returns the handle that loads them.
    fn loading_as_needed(
        &mut self,
        specs: &[ZoneSpec],
        sample_rate: u32,
    ) -> Arc<loading::InstrumentLoads> {
        let (loads, state, fills) = loading::InstrumentLoads::new(specs, sample_rate);
        self.loading = Some(state);
        self.fills = Some(fills);
        self.pending = vec![true; specs.len()];
        loads
    }

    /// Takes the zones whose recordings have arrived, handing back the
    /// empty audio each replaces. A zone pending has no voice, so none
    /// needs moving to the new audio.
    fn take_fills(&mut self) {
        let Some(fills) = self.fills.as_mut() else {
            return;
        };
        while let Some((zone, audio)) = fills.next() {
            // A zone whose `asset.N` was written since keeps what was
            // written: the recording it was built with comes too late.
            let Some(runtime) = (self.zones.get_mut(zone)).filter(|_| self.pending[zone]) else {
                fills.give_back(audio);
                continue;
            };
            let replaced = std::mem::replace(&mut runtime.audio, audio);
            fills.give_back(replaced);
            self.pending[zone] = false;
        }
    }

    fn control(&self, index: ControlIndex) -> Option<InstrumentControl> {
        control_at(index, self.zones.len())
    }

    /// The release fade's per-frame slope, and whether it follows the
    /// declick's curve: a release of 0 stops a note as a steal does.
    fn release_fade(&self) -> (f32, bool) {
        if self.release <= 0.0 {
            return (self.declick_step, true);
        }
        (
            1.0 / (self.release.max(RELEASE_RANGE.0) * self.sample_rate),
            false,
        )
    }
}

impl Module for SampleInstrument {
    fn name(&self) -> &str {
        "SampleInstrument"
    }

    fn process(&mut self, frames: usize) -> bool {
        self.take_fills();
        let release = self.release_fade();
        // A note off written for this sample fades over the release in
        // force as it sounds: one written beside it applies, whichever
        // came first, and one written later never reaches back.
        self.finish_events();

        for i in 0..frames {
            self.next_levels();
            let pedal = self.follow_pedal(i, release);
            let gate = self.inputs.gate(i);
            if gate > 0.5 && self.last_gate <= 0.5 {
                self.note_on(self.inputs.frequency(i), self.inputs.velocity(i));
            } else if gate <= 0.5 && self.last_gate > 0.5 {
                let note = note_from_freq(self.inputs.frequency(i));
                self.note_off(note, release, true, pedal);
            }
            self.last_gate = gate;

            let mut left = 0.0;
            let mut right = 0.0;
            let levels = &self.levels;
            for voice in self.voices.iter_mut() {
                if !voice.audible() {
                    continue;
                }
                if voice.active {
                    let (l, r) = voice.sample_frame();
                    let amp = voice.velocity * levels[voice.zone] * voice.release_gain();
                    left += l * amp;
                    right += r * amp;
                }
                // A stolen note keeps ringing on the same voice as it fades.
                let (fl, fr) = voice.fade_out();
                left += fl;
                right += fr;
                voice.advance();
            }
            self.outputs.set(i, left, right);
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
        &inputs::INPUTS
    }

    fn outputs(&self) -> &[&str] {
        &outputs::OUTPUTS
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

    fn set_input_connected(&mut self, index: usize, connected: bool) {
        self.inputs.set_connected(index, connected);
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        // Unpatched, `velocity` is full and `pedal` up.
        Some(if index == 2 { 1.0 } else { 0.0 })
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&self.table, &self.cells))
    }

    /// Note offs take the release in force, and notes the zone audio in
    /// force: a swap at a note's instant reaches it, whichever was written
    /// first.
    fn finish_events(&mut self) {
        if std::mem::take(&mut self.fresh_notes) {
            for voice in self.voices.iter_mut() {
                voice.fresh = false;
                voice.fade_fresh = false;
            }
        }
        if std::mem::take(&mut self.releasing) {
            let (step, curved) = self.release_fade();
            for voice in self.voices.iter_mut() {
                voice.take_release(step, curved);
            }
        }
    }

    /// A note plays as it applies, in the order written, and a note off
    /// fades over the release in force as the instrument next renders. A
    /// note reads back 0, as the instrument holds no note of its own.
    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        // Read as the instrument is built; a write is kept for a rebuild,
        // and its runtime loads what it asks for (see `loading`).
        if let (Some(InstrumentControl::Loading), RtValue::U32(_)) = (self.control(control), value)
        {
            return Ok(value);
        }
        let RtValue::F32(number) = value else {
            return Err(Refusal::Unsupported);
        };
        match self.control(control) {
            Some(InstrumentControl::Release) => {
                if !number.is_finite() {
                    return Err(Refusal::Invalid);
                }
                self.release = held_release(number);
                Ok(RtValue::F32(self.release))
            }
            Some(InstrumentControl::NoteOn) => {
                self.take_fills();
                let note = midi_note(number).ok_or(Refusal::Invalid)?;
                if let Some(slot) = self.note_on(Note::new(note).frequency(), 1.0) {
                    self.voices[slot].fresh = true;
                    self.fresh_notes = true;
                }
                Ok(RtValue::F32(0.0))
            }
            Some(InstrumentControl::NoteOff) => {
                let note = midi_note(number).ok_or(Refusal::Invalid)?;
                self.note_off_control(note);
                Ok(RtValue::F32(0.0))
            }
            Some(InstrumentControl::Level(zone)) => {
                let level = number.clamp(0.0, 2.0);
                self.set_level(zone, level);
                Ok(RtValue::F32(level))
            }
            _ => Err(Refusal::Unsupported),
        }
    }

    /// A zone's new audio plays from its next note: a voice sounding on
    /// the old buffer finishes on it, as each latched its own clone of the
    /// cache's buffer. A note started at the same instant, which has
    /// sounded nothing yet, takes the new audio. The zone audio it replaces
    /// is retired.
    #[allow(private_interfaces)]
    fn apply_payload(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        let Some(InstrumentControl::Asset(zone)) = self.control(control) else {
            return Err((Refusal::Unsupported, payload));
        };
        let audio = payload
            .downcast::<ZoneAudio>()
            .map_err(|payload| (Refusal::Invalid, payload))?;
        let replaced = std::mem::replace(&mut self.zones[zone].audio, audio);
        if let Some(pending) = self.pending.get_mut(zone) {
            *pending = false;
        }
        let audio = &self.zones[zone].audio;
        for voice in self.voices.iter_mut() {
            if voice.fresh && voice.zone == zone {
                voice.relatch(audio);
            }
            if voice.fade_fresh && voice.fade_zone == zone {
                voice.relatch_fade(audio);
            }
        }
        Ok(replaced.into())
    }

    fn controls(&self) -> Vec<ControlMeta> {
        local_controls(self)
    }

    fn get_control(&self, key: &str) -> Result<f32, String> {
        local_get(self, key)
    }

    fn set_control(&mut self, key: &str, value: f32) -> Result<(), String> {
        local_set(self, key, value)
    }
}

#[cfg(test)]
mod tests;
