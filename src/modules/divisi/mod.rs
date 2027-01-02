//! Divisi voice-allocation module.
//!
//! *Divisi* — the score direction that splits one section into independent
//! voices. This module turns a monophonic note stream (`frequency`, `gate`,
//! `velocity`) into per-voice streams so a bank of explicitly wired voice
//! modules can play overlapping notes. It contains only allocation logic;
//! the voices themselves are ordinary modules (or developments) connected by
//! ordinary, visible connections.
//!
//! On each `gate` rising edge the next pool voice is claimed round-robin —
//! with every voice busy that is classic steal-oldest — and the current
//! `frequency` and `velocity` are **latched** onto that voice's outputs for
//! the life of the note, so a ringing tail keeps its pitch and level while
//! later notes play. The falling edge gates off the most recently allocated
//! voice. A finite mono gate falls before it rises again, so the voice a note
//! claims, stolen or not, has already been gated off: a re-struck voice's
//! envelope retriggers on that fall, the one low sample of the gate itself (as
//! short as one sample when the input gate is). Nothing is dipped on top of it.
//!
//! With `reuse_pitch` on, a note goes instead to the voice last given its
//! pitch (within one cent), so a key struck twice hits the same voice again,
//! with whatever state it still holds: a string still moving, a resonator, a
//! sample tail. A pitch no voice holds takes the voice struck longest ago,
//! voices never struck first in index order. A reuse counts as a strike. A
//! note at a frequency of zero or less, or one that is not a number, never
//! matches a voice.
//!
//! With `note_off` wired from a source that holds several notes at once
//! (`note_player`), each note ends by itself, so a chord can be held (see
//! `chords`). Unwired, all is as above.
//!
//! # Configuration
//! - `voice_count`: Pool size, 1..=16 (default 1)
//! - `steal`: Voice-steal policy; only `"oldest"` (the default) exists today
//! - `reuse_pitch`: Send a repeated pitch back to the voice last given it
//!   (default false; `null` reads as absent)
//!
//! # Inputs
//! - `frequency`: Note pitch, latched per voice at note-on
//! - `gate`: Note gate; edges drive allocation
//! - `velocity`: Note level, latched per voice at note-on
//! - `note_off`: Which note ends, from a `note_player`'s output of that
//!   name; unwired, the gate's fall ends the most recent note
//!
//! # Outputs (per voice N in 0..voice_count)
//! - `frequency.N`, `gate.N`, `velocity.N`
//!
//! # Example
//!
//! ```rust,ignore
//! // A two-voice bank: divisi fans the sequencer's line across two voices.
//! {
//!   "modules": [
//!     { "id": "div", "type": "divisi", "config": { "voice_count": 2 } },
//!     { "id": "v1", "type": "piano_voice" },
//!     { "id": "v2", "type": "piano_voice" }
//!   ],
//!   "connections": [
//!     { "from": "div", "from_port": "frequency.0", "to": "v1", "to_port": "frequency" },
//!     { "from": "div", "from_port": "gate.0", "to": "v1", "to_port": "gate" },
//!     { "from": "div", "from_port": "velocity.0", "to": "v1", "to_port": "velocity" },
//!     { "from": "div", "from_port": "frequency.1", "to": "v2", "to_port": "frequency" },
//!     { "from": "div", "from_port": "gate.1", "to": "v2", "to_port": "gate" },
//!     { "from": "div", "from_port": "velocity.1", "to": "v2", "to_port": "velocity" }
//!   ]
//! }
//! ```

mod carry;
mod chords;
mod rest;

use self::chords::Chords;
use crate::factory::{ModuleBuildResult, ModuleFactory};
use crate::module_config::{ConfigKey, ConfigReader};
use crate::modules::indexed_names::IndexedNames;
use crate::modules::note_off::{same_note, NoteOff};
use crate::modules::ports::{rises, InputPorts};
use crate::{Module, MAX_BLOCK};

/// Upper bound on pool voices; bounds port count and per-block work.
pub const MAX_VOICES: usize = 16;

static FREQUENCY_NAMES: IndexedNames = IndexedNames::new("frequency", MAX_VOICES);
static GATE_NAMES: IndexedNames = IndexedNames::new("gate", MAX_VOICES);
static VELOCITY_NAMES: IndexedNames = IndexedNames::new("velocity", MAX_VOICES);

const INPUTS: [&str; 4] = ["frequency", "gate", "velocity", "note_off"];
const FREQUENCY_IN: usize = 0;
const GATE_IN: usize = 1;
const VELOCITY_IN: usize = 2;
const NOTE_OFF_IN: usize = 3;

/// Factory for constructing divisi modules from configuration.
pub struct DivisiFactory;

const TYPE_ID: &str = "divisi";
const VOICE_COUNT: ConfigKey = ConfigKey::integer("voice_count", 1, MAX_VOICES as i128);
const REUSE_PITCH: ConfigKey = ConfigKey::boolean("reuse_pitch");

impl ModuleFactory for DivisiFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[(
                "note_off",
                "Which note ends, from a note_player's note_off, so that chords hold; \
                 with nothing wired, the gate's fall ends the latest note",
            )],
            ..crate::PortDescriptions::NONE
        }
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const { &[VOICE_COUNT, ConfigKey::text("steal"), REUSE_PITCH] }
    }

    fn build(
        &self,
        _sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let voices = reader.int::<usize>(&VOICE_COUNT)?.unwrap_or(1);
        let reuse_pitch = reader.boolean(&REUSE_PITCH)?.unwrap_or(false);

        if let Some(steal) = config.get("steal") {
            match steal.as_str() {
                Some("oldest") => {}
                _ => return Err("divisi: unknown steal policy (only \"oldest\" exists)".into()),
            }
        }

        let divisi = Divisi::new(voices).with_pitch_reuse(reuse_pitch);
        Ok(ModuleBuildResult::module(divisi))
    }
}

/// Divisi voice allocator. See the module docs.
pub struct Divisi {
    voices: usize,
    output_names: Vec<&'static str>,
    inputs: InputPorts<{ INPUTS.len() }>,
    /// Per-voice output blocks: `frequency` at `v`, `gate` at `voices + v`,
    /// `velocity` at `2 * voices + v` — matching `output_names` order.
    outputs: Vec<[f32; MAX_BLOCK]>,
    latched_frequency: Vec<f32>,
    latched_velocity: Vec<f32>,
    /// Gate level currently held on each voice output (0.0 or 1.0).
    gate_state: Vec<f32>,
    /// Round-robin allocation cursor: the next voice to claim.
    cursor: usize,
    /// Voice holding the most recent note-on (receives the gate-off);
    /// `voices` once that voice left the pool in a carry (see `carry`).
    active: usize,
    /// The voice holding the most recent note left the pool in a carry
    /// with its gate still held: the next gate-off is its own.
    away: bool,
    /// The frame of this block's gate-off for the voice that left, if any.
    away_off: Option<usize>,
    last_gate_in: f32,
    /// Whether every voice's gate ended the last block at the level it
    /// holds, so the next block plays on from it unless the gate moves. A
    /// strike stealing a gated voice on a block's last frame ends it on its
    /// one-sample dip, and the voice's gate rises at the next block's
    /// start.
    gates_settled: bool,
    /// Whether a note goes to the voice last given its pitch (`reuse_pitch`).
    reuse_pitch: bool,
    /// Strikes so far, counting reuses; stamps `struck_at`.
    strikes: u64,
    /// Per voice, the strike that last claimed it; 0 for a voice never
    /// struck, which holds no pitch.
    struck_at: [u64; MAX_VOICES],
    /// How notes end while `note_off` is wired.
    chords: Chords,
}

impl Divisi {
    /// A pool of `voices` voices (held to 1 to [`MAX_VOICES`]), taken in turn.
    pub fn new(voices: usize) -> Self {
        let voices = voices.clamp(1, MAX_VOICES);
        let mut output_names = Vec::with_capacity(voices * 3);
        output_names.extend(FREQUENCY_NAMES.first(voices));
        output_names.extend(GATE_NAMES.first(voices));
        output_names.extend(VELOCITY_NAMES.first(voices));
        Self {
            voices,
            output_names,
            inputs: InputPorts::new(),
            outputs: vec![[0.0; MAX_BLOCK]; voices * 3],
            latched_frequency: vec![0.0; voices],
            latched_velocity: vec![1.0; voices],
            gate_state: vec![0.0; voices],
            cursor: 0,
            active: 0,
            away: false,
            away_off: None,
            last_gate_in: 0.0,
            gates_settled: true,
            reuse_pitch: false,
            strikes: 0,
            struck_at: [0; MAX_VOICES],
            chords: Chords::default(),
        }
    }

    /// Sets whether a note goes to the voice last given its pitch rather
    /// than the next voice in turn.
    pub fn with_pitch_reuse(mut self, reuse_pitch: bool) -> Self {
        self.reuse_pitch = reuse_pitch;
        self
    }

    /// The voice for a note at `frequency` under `reuse_pitch`: the voice
    /// last given that pitch (the most recently struck of those within one
    /// cent), else the voice struck longest ago (never-struck voices first,
    /// lowest index first). Counts the strike.
    fn claim_by_pitch(&mut self, frequency: f32) -> usize {
        let mut matched: Option<usize> = None;
        let mut oldest = 0;
        for v in 0..self.voices {
            let stamp = self.struck_at[v];
            let held = self.latched_frequency[v];
            // A voice never struck holds no pitch, whatever it latched.
            let same = stamp != 0 && same_note(frequency, held);
            if same && matched.is_none_or(|m| stamp > self.struck_at[m]) {
                matched = Some(v);
            }
            if stamp < self.struck_at[oldest] {
                oldest = v;
            }
        }
        let v = matched.unwrap_or(oldest);
        self.strikes += 1;
        self.struck_at[v] = self.strikes;
        v
    }

    /// The output port of `voice`'s gate. Its frequency port is `voice`.
    #[inline]
    fn gate_index(&self, voice: usize) -> usize {
        self.voices + voice
    }

    /// The output port of `voice`'s velocity.
    #[inline]
    fn velocity_index(&self, voice: usize) -> usize {
        2 * self.voices + voice
    }
}

impl Module for Divisi {
    fn name(&self) -> &str {
        "Divisi"
    }

    fn process(&mut self, frames: usize) -> bool {
        // Prime every voice's outputs with its held state; note edges below
        // overwrite tails of these blocks.
        for v in 0..self.voices {
            let frequency = self.latched_frequency[v];
            let velocity = self.latched_velocity[v];
            let gate = self.gate_state[v];
            let (gi, vi) = (self.gate_index(v), self.velocity_index(v));
            self.outputs[v][..frames].fill(frequency);
            self.outputs[gi][..frames].fill(gate);
            self.outputs[vi][..frames].fill(velocity);
        }

        self.away_off = None;
        self.chords.begin(self.last_gate_in);
        let mut last = self.last_gate_in;
        for i in 0..frames {
            let gate_in = self.inputs.at(GATE_IN, i);
            let struck = rises(gate_in, last);
            // The voices whose notes `note_off` ends on this frame.
            let ended = match NoteOff::read(self.inputs.at(NOTE_OFF_IN, i)) {
                NoteOff::Unsaid if !self.chords.on => 0,
                said => self.end_as_said(said, gate_in > 0.5 && !struck, i, frames),
            };
            if struck {
                // Note-on: claim the voice for this note.
                let v = if self.chords.on {
                    self.claim_free(self.inputs.at(FREQUENCY_IN, i))
                } else if self.reuse_pitch {
                    self.claim_by_pitch(self.inputs.at(FREQUENCY_IN, i))
                } else {
                    // The least recently allocated voice.
                    let v = self.cursor;
                    self.cursor = (self.cursor + 1) % self.voices;
                    // Stamped in either mode, so a carry can tell whether
                    // the pool has gone round (see `carry`).
                    self.strikes += 1;
                    self.struck_at[v] = self.strikes;
                    v
                };
                self.active = v;

                let frequency = self.inputs.at(FREQUENCY_IN, i);
                let velocity = self.inputs.at(VELOCITY_IN, i);
                self.latched_frequency[v] = frequency;
                self.latched_velocity[v] = velocity;
                let vi = self.velocity_index(v);
                self.outputs[v][i..frames].fill(frequency);
                self.outputs[vi][i..frames].fill(velocity);

                let gi = self.gate_index(v);
                if self.gate_state[v] > 0.5 || ended & (1 << v) != 0 {
                    // A finite mono gate has always fallen, gating its voice
                    // off, before it rises again, so no such stream reaches
                    // this branch. A NaN gate fires neither edge and can
                    // strand a gated voice, a chord can hold more notes than
                    // there are voices, and one can end on the frame another
                    // starts: the one-sample dip then gives the voice's
                    // envelope a fresh rising edge.
                    self.outputs[gi][i] = 0.0;
                    if i + 1 < frames {
                        self.outputs[gi][i + 1..frames].fill(1.0);
                    }
                } else {
                    self.outputs[gi][i..frames].fill(1.0);
                }
                self.gate_state[v] = 1.0;
            } else if gate_in <= 0.5 && last > 0.5 && !self.chords.on {
                // Note-off: gate off the most recent note; older ringing
                // voices keep whatever their envelopes are doing.
                // The voice holding it may have left the pool in a carry,
                // to ring out where the carry put it.
                if self.active < self.voices {
                    let gi = self.gate_index(self.active);
                    self.outputs[gi][i..frames].fill(0.0);
                    self.gate_state[self.active] = 0.0;
                } else if self.away {
                    self.away = false;
                    self.away_off = Some(i);
                }
            }
            last = gate_in;
        }
        self.last_gate_in = last;
        if frames > 0 {
            self.gates_settled = (0..self.voices)
                .all(|v| self.outputs[self.gate_index(v)][frames - 1] == self.gate_state[v]);
        }

        true
    }

    fn skip(&self, _inputs: &dyn crate::InputBounds) -> crate::Skip {
        self.rest_skip()
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn silent_while(&self, output: usize) -> Option<crate::Ports> {
        self.rest_silent_while(output)
    }

    fn inputs(&self) -> &[&str] {
        &INPUTS
    }

    fn outputs(&self) -> &[&str] {
        &self.output_names
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        self.inputs.block_mut(index)
    }

    fn output_block(&self, index: usize) -> &[f32] {
        &self.outputs[index]
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        self.inputs.set(&INPUTS, port, value)
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        let index = self
            .output_names
            .iter()
            .position(|name| *name == port)
            .ok_or_else(|| format!("Unknown output port: {}", port))?;
        Ok(self.outputs[index][0])
    }
}

#[cfg(test)]
mod tests;
