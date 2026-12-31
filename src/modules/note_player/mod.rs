//! Note player: plays the notes it is sent, for a person or an agent to play
//! a piece by hand.
//!
//! `note_on` presses a key and `note_off` lets it go. Its outputs are a
//! sequencer's, so an instrument is wired to it the same way:
//!
//! ```json
//! { "modules": [
//!     { "id": "keys", "type": "note_player" },
//!     { "id": "string", "type": "struck_string" },
//!     { "id": "dac", "type": "dac" }
//!   ],
//!   "connections": [
//!     { "from": "keys", "from_port": "frequency", "to": "string", "to_port": "frequency" },
//!     { "from": "keys", "from_port": "gate", "to": "string", "to_port": "gate" },
//!     { "from": "keys", "from_port": "velocity", "to": "string", "to_port": "velocity" },
//!     { "from": "string", "from_port": "audio", "to": "dac", "to_port": "audio" }
//!   ] }
//! ```
//!
//! A press names a note, and how hard if it says: `60`, or `"60 0.3"`. One
//! that does not say plays as hard as the `velocity` control. A strength of 0
//! is the softest touch, not silence.
//!
//! It plays one note at a time. A press ends the note before it, and letting
//! go of any key but the last one pressed changes nothing. Every press is
//! heard, in the order sent: several that arrive together each sound for a
//! hundredth of a second at least, and the same key twice strikes twice.
//!
//! With `voice_count` it holds that many at once, so chords can be played.
//! Its gate then says whether the note struck last is held, and `note_off`
//! ends the others, each as its own key comes up. Wire that output to the
//! input of the same name on the instrument (a sampled one, one given a
//! `voice_count` of its own, or a `divisi` before single voices), beside the
//! other three and changed by nothing on the way, as it names a note by its
//! pitch:
//!
//! ```json
//! { "modules": [
//!     { "id": "keys", "type": "note_player", "config": { "voice_count": 8 } },
//!     { "id": "pad", "type": "pad", "config": { "voice_count": 8 } }
//!   ],
//!   "connections": [
//!     { "from": "keys", "from_port": "frequency", "to": "pad", "to_port": "frequency" },
//!     { "from": "keys", "from_port": "gate", "to": "pad", "to_port": "gate" },
//!     { "from": "keys", "from_port": "velocity", "to": "pad", "to_port": "velocity" },
//!     { "from": "keys", "from_port": "note_off", "to": "pad", "to_port": "note_off" }
//!   ] }
//! ```
//!
//! Pressing one key more than it holds ends the note held longest, and
//! letting that key go then changes nothing. Presses that arrive together
//! are struck two samples apart. An instrument without `note_off` plays the
//! note struck last alone, as if there were no `voice_count`.
//!
//! No note can be left sounding by whoever pressed it going away. Each ends
//! by itself 4 seconds after its press unless `note_hold` says its key is
//! still down, which starts the 4 seconds again: a page with a key held sends
//! one every second or so.
//!
//! Its `velocity` changes at once, as each note is struck. Wire it to an
//! instrument's velocity, which is read at the strike; one wired to a bare
//! level cuts or swells the tail of the note before.
//!
//! A key pressed while the piece is paused is dropped, and stays silent as the
//! piece resumes; a press timed for later waits, and plays at its time. A key
//! held when the piece paused sounds on, unless it was let go meanwhile.
//!
//! What it plays is not part of the document: presses are never recorded
//! there, and a piece loads with every key up. At the top level of a piece
//! the notes it plays are listed as a sequencer's are.

use std::sync::Arc;

use crate::control_request::{
    apply_held, ControlCells, ControlIndex, ControlTable, Refusal, RtValue,
};
use crate::factory::{start_floats, ModuleBuildResult, ModuleFactory};
use crate::module_config::{ConfigKey, ConfigReader};
use crate::{InputBounds, Module, Ports, Skip};

use self::controls::{Press, DEFAULT_VELOCITY, NOTE_HOLD, NOTE_OFF, NOTE_ON, TABLE, VELOCITY};
use self::hand::{Hand, Played};
use super::divisi::MAX_VOICES;
use super::ports::OutputPorts;

mod controls;
mod hand;
#[cfg(test)]
mod tests;

const TYPE_ID: &str = "note_player";
const OUTPUTS: [&str; 4] = ["frequency", "gate", "velocity", "note_off"];

const VELOCITY_KEY: ConfigKey = ConfigKey::float("velocity");
const VOICE_COUNT: ConfigKey = ConfigKey::integer("voice_count", 1, MAX_VOICES as i128);

/// Factory for constructing [`NotePlayer`] modules.
pub struct NotePlayerFactory;

impl ModuleFactory for NotePlayerFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[],
            outputs: &[
                ("frequency", "Pitch of the latest note in Hz, for an instrument's frequency; it stays as the note rings out, and is 0 before the first"),
                ("gate", "Gate held while the key pressed last is down; it drops for a sample between two notes, so each one strikes"),
                ("velocity", "How hard the latest note was struck, 0 to 1, set as its gate rises"),
                ("note_off", "Which note ends, for an instrument's note_off, so that chords hold: needed where voice_count is more than 1"),
            ],
        }
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        &[VELOCITY_KEY, VOICE_COUNT]
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let (cells, surface) = start_floats(&TABLE, &reader, &[VELOCITY_KEY])?;
        let voices = reader.int::<usize>(&VOICE_COUNT)?.unwrap_or(1);
        let player = NotePlayer::with_cells(sample_rate, voices, cells);
        Ok(ModuleBuildResult::module(player).with_controls(surface))
    }
}

/// Plays the notes it is sent, one at a time or as chords.
///
/// # Outputs
/// - `frequency`: the latest note's, in Hz
/// - `gate`: high while the latest note's key is down
/// - `velocity`: how hard the latest note was struck
/// - `note_off`: which note ends, for an instrument's input of that name
///
/// # Controls
/// - `note_on`: presses a key: a note, and how hard if it says
/// - `note_off`: lets a key go
/// - `note_hold`: says a key is still down
/// - `velocity`: how hard a press that does not say plays (default 0.8)
///
/// # Config
/// - `velocity`
/// - `voice_count`: how many notes it holds at once, 1 to 16 (default 1)
pub struct NotePlayer {
    velocity: f32,
    hand: Hand,
    cells: Arc<ControlCells>,
    outputs: OutputPorts<{ OUTPUTS.len() }>,
}

impl NotePlayer {
    /// A player of up to `voices` notes at once with every key up, its
    /// controls at what `cells` hold.
    fn with_cells(sample_rate: u32, voices: usize, cells: Arc<ControlCells>) -> Self {
        let hand = Hand::new(sample_rate, voices);
        let mut player = Self {
            velocity: DEFAULT_VELOCITY,
            outputs: OutputPorts::new(frame(hand.played())),
            hand,
            cells,
        };
        apply_held(&mut player, &[]);
        player
    }
}

/// `played` in the order of [`OUTPUTS`].
fn frame(played: Played) -> [f32; OUTPUTS.len()] {
    let gate = if played.gate { 1.0 } else { 0.0 };
    [played.frequency, gate, played.velocity, played.note_off]
}

impl Module for NotePlayer {
    fn name(&self) -> &str {
        "NotePlayer"
    }

    fn process(&mut self, frames: usize) -> bool {
        for i in 0..frames {
            self.outputs.set(i, frame(self.hand.play()));
        }
        true
    }

    /// With every key up it plays the same frame until a press.
    fn skip(&self, _inputs: &dyn InputBounds) -> Skip {
        match self.hand.idle() {
            true => Skip::Still(0),
            false => Skip::Never,
        }
    }

    fn silent_while(&self, output: usize) -> Option<Ports> {
        let last = frame(self.hand.played()).get(output).copied();
        (self.hand.idle() && last == Some(0.0)).then_some(0)
    }

    fn inputs(&self) -> &[&str] {
        &[]
    }

    fn outputs(&self) -> &[&str] {
        &OUTPUTS
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        &mut []
    }

    fn output_block(&self, index: usize) -> &[f32] {
        self.outputs.block(index)
    }

    fn set_input(&mut self, port: &str, _value: f32) -> Result<(), String> {
        Err(format!("Unknown input port: {port}"))
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(&OUTPUTS, port)
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        match (control, value) {
            (VELOCITY, RtValue::F32(velocity)) => {
                self.velocity = velocity.clamp(0.0, 1.0);
                return Ok(RtValue::F32(self.velocity));
            }
            (NOTE_ON, RtValue::I32(packed)) => {
                let press = Press::unpacked(packed).ok_or(Refusal::Invalid)?;
                if !self.hand.press(press, self.velocity) {
                    return Err(Refusal::PendingFull);
                }
            }
            (NOTE_OFF, RtValue::I32(note)) => self.hand.release(whole(note)?),
            (NOTE_HOLD, RtValue::I32(note)) => self.hand.hold(whole(note)?),
            _ => return Err(Refusal::Unsupported),
        }
        Ok(RtValue::I32(0))
    }
}

fn whole(note: i32) -> Result<u8, Refusal> {
    u8::try_from(note).map_err(|_| Refusal::Invalid)
}
