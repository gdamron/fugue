//! The controls the step and cell sequencers share: what each declares, how
//! a config sets it, and how it reaches the [`StepVoice`].

use super::grace::{DEFAULT_GRACE_DURATION, MAX_GRACE_DURATION, MIN_GRACE_DURATION};
use super::voice::StepVoice;
use super::{DEFAULT_GATE_LENGTH, DEFAULT_ROOT_NOTE};
use crate::control_request::{ControlCells, ControlDecl, ControlIndex, DeclKind, Refusal, RtValue};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{or_warn, ConfigKey, ConfigReader};
use crate::{ControlSurface, StepFields};
use std::borrow::Cow::Borrowed;

pub(crate) const ROOT_NOTE_KEY: ConfigKey = ConfigKey::int::<u8>("root_note");
pub(crate) const STEP_COUNT_KEY: ConfigKey = ConfigKey::int::<usize>("step_count");
pub(crate) const GATE_LENGTH_KEY: ConfigKey = ConfigKey::float("gate_length");
pub(crate) const MODE_KEY: ConfigKey = ConfigKey::text("mode");
pub(crate) const GRACE_DURATION_KEY: ConfigKey = ConfigKey::float("grace_duration");
pub(crate) const GRACE_PLACEMENT_KEY: ConfigKey = ConfigKey::text("grace_placement");

const MODES: &[&str] = &["loop", "one_shot"];
const GRACE_PLACEMENTS: &[&str] = &["before", "on_beat"];

pub(crate) const ROOT_NOTE_DECL: ControlDecl = ControlDecl::new(
    "root_note",
    DeclKind::Integer { min: 0, max: 127 },
    RtValue::I32(DEFAULT_ROOT_NOTE as i32),
    "Root MIDI note",
)
.clamped(0.0, 127.0)
.note();

pub(crate) const GATE_LENGTH_DECL: ControlDecl = ControlDecl::new(
    "gate_length",
    DeclKind::Number { min: 0.0, max: 1.0 },
    RtValue::F32(DEFAULT_GATE_LENGTH),
    "Default gate length ratio",
)
.clamped(0.0, 1.0);

pub(crate) const GRACE_DURATION_DECL: ControlDecl = ControlDecl::new(
    "grace_duration",
    DeclKind::Number {
        min: MIN_GRACE_DURATION,
        max: MAX_GRACE_DURATION,
    },
    RtValue::F32(DEFAULT_GRACE_DURATION),
    "Duration of a single grace note in seconds",
)
.unit("s")
.clamped(MIN_GRACE_DURATION, MAX_GRACE_DURATION);

pub(crate) const fn mode_decl(description: &'static str) -> ControlDecl {
    ControlDecl::new(
        "mode",
        DeclKind::Choice(MODES),
        RtValue::U32(0),
        description,
    )
}

pub(crate) const fn grace_placement_decl(description: &'static str) -> ControlDecl {
    ControlDecl::new(
        "grace_placement",
        DeclKind::Choice(GRACE_PLACEMENTS),
        RtValue::U32(0),
        description,
    )
}

/// The fields of a stored step (see [`super::Step`]).
pub(crate) const STEP_FIELDS: StepFields = StepFields {
    note: Borrowed("note"),
    gate_length: Borrowed("gate_length"),
    held: Borrowed("held"),
    velocity: Borrowed("velocity"),
    grace: Borrowed("grace"),
};

/// Where the shared controls are in a sequencer's own table.
pub(crate) struct VoiceControls {
    pub root_note: ControlIndex,
    pub gate_length: ControlIndex,
    pub mode: ControlIndex,
    pub grace_duration: ControlIndex,
    pub grace_placement: ControlIndex,
}

impl VoiceControls {
    /// Sets the shared controls a config names, in the `cells` that `surface`
    /// writes. A `mode` or `grace_placement` that is not text is ignored,
    /// with a load warning.
    pub fn configure(
        &self,
        reader: &ConfigReader,
        cells: &ControlCells,
        surface: &DeclaredSurface,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(note) = reader.int::<u8>(&ROOT_NOTE_KEY)? {
            cells.publish(self.root_note, RtValue::I32(i32::from(note)));
        }
        for (key, control) in [
            (GATE_LENGTH_KEY, self.gate_length),
            (GRACE_DURATION_KEY, self.grace_duration),
        ] {
            if let Some(value) = reader.float(&key)? {
                cells.publish(control, RtValue::F32(value));
            }
        }
        for (key, choices) in [(MODE_KEY, MODES), (GRACE_PLACEMENT_KEY, GRACE_PLACEMENTS)] {
            let choice = reader.text(&key).map_err(|mut error| {
                error.refusal.expected = format!("one of {}", choices.join(", "));
                error
            });
            if let Some(text) = or_warn(choice) {
                surface.set_control(key.key, text.into())?;
            }
        }
        Ok(())
    }

    /// Applies a write of a shared control to `voice`, returning what it then
    /// holds. Allocation-, free- and lock-free.
    pub fn apply(
        &self,
        voice: &mut StepVoice,
        control: ControlIndex,
        value: RtValue,
    ) -> Result<RtValue, Refusal> {
        Ok(match value {
            RtValue::I32(note) if control == self.root_note => {
                voice.root_note = note.clamp(0, 127) as u8;
                RtValue::I32(i32::from(voice.root_note))
            }
            RtValue::F32(ratio) if control == self.gate_length => {
                voice.gate_length = ratio.clamp(0.0, 1.0);
                RtValue::F32(voice.gate_length)
            }
            RtValue::F32(seconds) if control == self.grace_duration => {
                let seconds = seconds.clamp(MIN_GRACE_DURATION, MAX_GRACE_DURATION);
                voice.set_grace_duration(seconds);
                RtValue::F32(seconds)
            }
            RtValue::U32(choice) if control == self.mode => {
                voice.one_shot = second_of_two(choice)?;
                value
            }
            RtValue::U32(choice) if control == self.grace_placement => {
                voice.grace_on_beat = second_of_two(choice)?;
                value
            }
            _ => return Err(Refusal::Unsupported),
        })
    }
}

fn second_of_two(choice: u32) -> Result<bool, Refusal> {
    match choice {
        0 | 1 => Ok(choice == 1),
        _ => Err(Refusal::Invalid),
    }
}
