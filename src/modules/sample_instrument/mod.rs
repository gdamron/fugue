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
//! events, and per zone `root_note.N` (fixed), `asset.N` and `level.N`. A
//! note written by a control thread is a request, applied at a block
//! boundary in the order sent; a scheduler's notes are queued, every one
//! kept, so a chord at one step plays whole (see `controls`).
//!
//! # Inputs
//! - `frequency`: Note pitch in Hz, latched at note-on
//! - `gate`: Note gate; rising edge starts, falling edge releases
//! - `velocity`: Note level, latched at note-on (1.0 when unconnected)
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
use crate::module_config::{finite_f32, whole_number, whole_number_in, ConfigKey, ConfigReader};
use crate::modules::mixer::gain_ramp_frames;
use crate::modules::sample_loading::check_entry_fields;
use crate::music::Note;
use crate::payload::{Payload, Retired, Shared};
use crate::{ControlMeta, Module};

pub use self::controls::{LoopSpec, ZoneSpec};
pub use self::voice::MAX_VOICES;

use self::controls::{control_at, index_of, midi_note, InstrumentControl, ZoneAudio};
use self::controls::{held_release, RELEASE_RANGE};
use self::velocity::{parse_velocity_range, VelocityRange};
use self::voice::{note_from_freq, resolve_zone, Voice, ZoneRuntime};

mod controls;
mod inputs;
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
/// The fields a `zones` entry takes.
const ZONE_FIELDS: &[&str] = &[
    "root_note",
    "key_range",
    "velocity_range",
    "asset",
    "level",
    "loop",
];

impl ModuleFactory for SampleInstrumentFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const { &[VOICE_COUNT, RELEASE, ConfigKey::json("zones")] }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let (specs, voices, release) = parse_config(config)?;
        let built = controls::build(sample_rate, release, &specs)?;
        // A recorded `level.N` write is later than the zone's authored
        // level, so it wins; a `root_note.N` is refused, as a live write is.
        crate::factory::apply_control_keys(&built.surface, config, |key| {
            key.starts_with("level.") || key.starts_with("root_note.")
        })?;
        let instrument = SampleInstrument::new(
            built.table,
            built.cells,
            &specs,
            built.audio,
            voices,
            sample_rate,
        );

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(instrument)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(built.surface)),
            sink: None,
        })
    }
}

/// Parses the `zones` list plus pool-wide settings. A missing or null
/// config builds an empty instrument (module type discovery constructs
/// every type with a null config).
fn parse_config(config: &serde_json::Value) -> Result<(Vec<ZoneSpec>, usize, f32), String> {
    let reader = ConfigReader::new(TYPE_ID, config);
    let voices = reader
        .int::<usize>(&VOICE_COUNT)
        .map_err(|error| error.to_string())?
        .unwrap_or(DEFAULT_VOICE_COUNT);

    let release = match reader.float(&RELEASE).map_err(|error| error.to_string())? {
        None => DEFAULT_RELEASE,
        Some(release) => held_release(release),
    };

    let Some(zones) = config.get("zones") else {
        return Ok((Vec::new(), voices, release));
    };
    let Some(entries) = zones.as_array() else {
        return Err("'zones' must be an array of zone objects".to_string());
    };

    let mut specs: Vec<ZoneSpec> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let zone = entry
            .as_object()
            .ok_or_else(|| format!("zones[{}] must be an object", index))?;
        specs.push(parse_zone(zone, index, &reader)?);
    }
    Ok((specs, voices, release))
}

fn parse_zone(
    zone: &serde_json::Map<String, serde_json::Value>,
    index: usize,
    reader: &ConfigReader,
) -> Result<ZoneSpec, String> {
    check_entry_fields(zone, &format!("zones[{index}]"), ZONE_FIELDS)?;
    let midi_note = |value, path: String| {
        whole_number_in::<u8>(value, 0, 127).map_err(|r| reader.refuse(&path, r).to_string())
    };
    let root_note = zone.get("root_note").ok_or_else(|| {
        format!(
            "zones[{}]: 'root_note' must be a MIDI note number 0..=127",
            index
        )
    })?;
    let root_note = midi_note(root_note, format!("zones[{index}].root_note"))?;

    let (key_low, key_high) = match zone.get("key_range") {
        // A zone without a range covers only its root note; other notes reach
        // it through nearest-zone resolution.
        None => (root_note, root_note),
        Some(value) => {
            let range = value
                .as_array()
                .filter(|range| range.len() == 2)
                .ok_or_else(|| format!("zones[{}]: 'key_range' must be [low, high]", index))?;
            let low = midi_note(&range[0], format!("zones[{index}].key_range[0]"))?;
            let high = midi_note(&range[1], format!("zones[{index}].key_range[1]"))?;
            if low > high {
                return Err(format!("zones[{}]: 'key_range' low exceeds high", index));
            }
            (low, high)
        }
    };

    let velocity = match zone.get("velocity_range") {
        Some(value) => parse_velocity_range(value, index, reader)?,
        None => VelocityRange::FULL,
    };

    let asset = zone
        .get("asset")
        .ok_or_else(|| format!("zones[{}] is missing 'asset'", index))?;
    let asset: crate::pkg::AudioAssetRef = serde_json::from_value(asset.clone())
        .map_err(|err| format!("zones[{}]: invalid asset reference: {}", index, err))?;
    let asset = match asset {
        crate::pkg::AudioAssetRef::Text(text) => text,
        crate::pkg::AudioAssetRef::Local { path } => path,
    };

    let level = match zone.get("level") {
        Some(value) => finite_f32(value).map_err(|r| {
            reader
                .refuse(&format!("zones[{index}].level"), r)
                .to_string()
        })?,
        None => 1.0,
    };

    let loop_spec = zone
        .get("loop")
        .map(|value| parse_loop(value, index, reader))
        .transpose()?;

    Ok(ZoneSpec {
        root_note,
        key_low,
        key_high,
        velocity,
        asset,
        level,
        loop_spec,
    })
}

fn parse_loop(
    value: &serde_json::Value,
    index: usize,
    reader: &ConfigReader,
) -> Result<LoopSpec, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("zones[{}]: 'loop' must be an object", index))?;
    let frames = |key: &str| {
        object.get(key).map(|value| {
            whole_number::<u64>(value).map_err(|r| {
                reader
                    .refuse(&format!("zones[{index}].loop.{key}"), r)
                    .to_string()
            })
        })
    };
    let start_frames = frames("start_frames")
        .ok_or_else(|| format!("zones[{}]: loop is missing 'start_frames'", index))??;
    let end_frames = frames("end_frames")
        .ok_or_else(|| format!("zones[{}]: loop is missing 'end_frames'", index))??;
    let crossfade_frames = frames("crossfade_frames").transpose()?.unwrap_or(0);
    if end_frames <= start_frames {
        return Err(format!(
            "zones[{}]: loop end_frames must be greater than start_frames",
            index
        ));
    }
    Ok(LoopSpec {
        start_frames,
        end_frames,
        crossfade_frames,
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

    /// Starts a note, returning the voice it took.
    fn note_on(&mut self, freq: f32, velocity: f32) -> Option<usize> {
        if !freq.is_finite() || freq <= 0.0 {
            return None;
        }
        let note = note_from_freq(freq);
        let zone_index = resolve_zone(&self.zones, note, velocity)?;
        let ratio = f64::from(freq) / f64::from(self.zones[zone_index].root_freq);

        // A zone silent since a write plays its next note at the level
        // written, not partway along a glide.
        if !self.sounds(zone_index) {
            self.settle_level(zone_index);
        }
        let slot = self.claim_voice(note, zone_index);
        // Taking over a sounding voice would cut its waveform mid-cycle;
        // hand the old note to the crossfade slot so it rings out instead.
        if self.voices[slot].active {
            let voice = &self.voices[slot];
            let amp = voice.velocity * self.levels[voice.zone] * voice.release_gain();
            self.voices[slot].begin_steal_fade(amp, self.declick_step);
        }
        self.voices[slot].start(
            note,
            zone_index,
            &self.zones[zone_index],
            ratio,
            velocity,
            self.next_started,
        );
        self.next_started = self.next_started.wrapping_add(1);
        Some(slot)
    }

    /// Picks the voice for a note-on. Keyed by note and zone: a note
    /// already sounding on the same zone retriggers its own voice, so
    /// distinct notes sharing a sparse zone never choke each other, and a
    /// note struck at another dynamic leaves the first ringing on its own
    /// recording. Otherwise an idle voice, then steal-oldest (preferring
    /// voices already releasing).
    fn claim_voice(&self, note: u8, zone: usize) -> usize {
        let mut idle = None;
        let mut oldest_releasing: Option<(usize, u64)> = None;
        let mut oldest: Option<(usize, u64)> = None;
        for (index, voice) in self.voices.iter().enumerate() {
            if !voice.active {
                idle.get_or_insert(index);
                continue;
            }
            if voice.note == note && voice.zone == zone {
                return index;
            }
            if !voice.held
                && oldest_releasing
                    .map(|(_, s)| voice.started < s)
                    .unwrap_or(true)
            {
                oldest_releasing = Some((index, voice.started));
            }
            if oldest.map(|(_, s)| voice.started < s).unwrap_or(true) {
                oldest = Some((index, voice.started));
            }
        }
        idle.or(oldest_releasing.map(|(index, _)| index))
            .or(oldest.map(|(index, _)| index))
            .unwrap_or(0)
    }

    /// Releases the held voices keyed by `note`: one per zone, as a key
    /// struck at two dynamics sounds on two. With `fallback_newest`
    /// (the gate-input path, where a falling edge always means "the note
    /// that just ended") an unmatched note releases the most recently
    /// started held voice instead; the explicit `note_off` control stays
    /// strictly keyed, so releasing a note the pool already stole is a
    /// no-op rather than cutting an unrelated held note.
    fn note_off(&mut self, note: u8, (step, curved): (f32, bool), fallback_newest: bool) {
        let mut matched = false;
        let mut newest_held: Option<(usize, u64)> = None;
        for voice in self.voices.iter_mut() {
            if voice.active && voice.held && voice.note == note {
                voice.release(step, curved);
                matched = true;
            }
        }
        if matched || !fallback_newest {
            return;
        }
        for (index, voice) in self.voices.iter().enumerate() {
            if voice.active
                && voice.held
                && newest_held.map(|(_, s)| voice.started > s).unwrap_or(true)
            {
                newest_held = Some((index, voice.started));
            }
        }
        if let Some((index, _)) = newest_held {
            self.voices[index].release(step, curved);
        }
    }
}

impl Module for SampleInstrument {
    fn name(&self) -> &str {
        "SampleInstrument"
    }

    fn process(&mut self, frames: usize) -> bool {
        let release = self.release_fade();
        // A note off written for this sample fades over the release in
        // force as it sounds: one written beside it applies, whichever
        // came first, and one written later never reaches back.
        self.finish_events();

        for i in 0..frames {
            self.next_levels();
            let gate = self.inputs.gate(i);
            if gate > 0.5 && self.last_gate <= 0.5 {
                self.note_on(self.inputs.frequency(i), self.inputs.velocity(i));
            } else if gate <= 0.5 && self.last_gate > 0.5 {
                self.note_off(note_from_freq(self.inputs.frequency(i)), release, true);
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
        // Unpatched, `velocity` is full.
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
                let note = midi_note(number).ok_or(Refusal::Invalid)?;
                if let Some(slot) = self.note_on(Note::new(note).frequency(), 1.0) {
                    self.voices[slot].fresh = true;
                    self.fresh_notes = true;
                }
                Ok(RtValue::F32(0.0))
            }
            Some(InstrumentControl::NoteOff) => {
                let note = midi_note(number).ok_or(Refusal::Invalid)?;
                // Its fade is set as the block starts (see `process`).
                self.note_off(note, (0.0, false), false);
                self.releasing = true;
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
