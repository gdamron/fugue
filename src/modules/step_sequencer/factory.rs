//! Building a step sequencer from its config.

use super::controls::{GRACE_PLACEMENTS, MODES};
use super::*;
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{or_warn, ConfigKey, ConfigReader};
use crate::payload::Shared;
use crate::ControlSurface;

/// Factory for constructing StepSequencer modules from configuration.
///
/// # Configuration Options
///
/// - `root_note` (u8): Root MIDI note added to step values (default: 48, C3)
/// - `step_count` (usize): Number of steps in pattern (default: 16)
/// - `gate_length` (f32): Default gate length ratio 0.0-1.0 (default: 0.5)
/// - `mode` (string): `"loop"` (default) or `"one_shot"` (play once, fire `ended`)
/// - `grace_duration` (f32): Seconds per grace note (default: 0.06)
/// - `pattern` (array): Array of step objects, or the same array as JSON text
///   (the form a written `pattern` control records)
///
/// # Step Object Format
///
/// ```json
/// { "note": 0, "gate_length": 0.8 }  // Note with custom gate length
/// { "note": 7, "velocity": 0.5 }      // Velocity on the `velocity` output
/// { "note": 7 }               // Note with default gate length
/// { "note": null }            // Rest (no note)
/// ```
///
/// # Example
///
/// ```json
/// {
///   "id": "bass_seq",
///   "type": "step_sequencer",
///   "config": {
///     "root_note": 36,
///     "step_count": 16,
///     "gate_length": 0.5,
///     "pattern": [
///       { "note": 0, "gate_length": 0.8 },
///       { "note": null },
///       { "note": 7 },
///       { "note": 5 }
///     ]
///   }
/// }
/// ```
pub struct StepSequencerFactory;

const TYPE_ID: &str = "step_sequencer";
const ROOT_NOTE: ConfigKey = ConfigKey::int::<u8>("root_note");
const STEP_COUNT: ConfigKey = ConfigKey::int::<usize>("step_count");
const GATE_LENGTH: ConfigKey = ConfigKey::float("gate_length");
const GRACE_DURATION: ConfigKey = ConfigKey::float("grace_duration");
pub(crate) const MODE: ConfigKey = ConfigKey::text("mode");
pub(crate) const GRACE_PLACEMENT: ConfigKey = ConfigKey::text("grace_placement");

/// Applies the choices both sequencers' configs name: `mode` and
/// `grace_placement`. One that is not text is ignored, with a load warning.
pub(crate) fn apply_choices(
    reader: &ConfigReader,
    surface: &DeclaredSurface,
) -> Result<(), Box<dyn std::error::Error>> {
    for (key, choices) in [(MODE, MODES), (GRACE_PLACEMENT, GRACE_PLACEMENTS)] {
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

impl ModuleFactory for StepSequencerFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[
                ("clock", "Gate: each rising edge moves to the next step (from a clock's beat, say)"),
                ("reset", "Gate: a rising edge goes back to step 0, which the next clock edge plays, and lets a one_shot pattern play again"),
            ],
            outputs: &[
                ("frequency", "Pitch of the current note in Hz, for an oscillator's frequency; 0 during a rest"),
                ("gate", "Gate held while a note sounds: for gate_length of its step, and on through held steps; low on a rest"),
                ("velocity", "The latest note's velocity, 0 to 1, set as its gate rises"),
                ("step", "The current step's number, from 0"),
                ("ended", "Gate that rises when a one_shot pattern finishes and stays high until reset or a switch to loop"),
            ],
        }
    }

    fn stored_notes(&self) -> Option<crate::StoredNotes> {
        Some(controls::stored_notes())
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const {
            &[
                ROOT_NOTE,
                STEP_COUNT,
                GATE_LENGTH,
                GRACE_DURATION,
                ConfigKey::json("pattern"),
                MODE,
                GRACE_PLACEMENT,
            ]
        }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let root_note = reader.int::<u8>(&ROOT_NOTE)?.unwrap_or(DEFAULT_ROOT_NOTE);
        let step_count = reader.int::<usize>(&STEP_COUNT)?.unwrap_or(DEFAULT_STEPS);
        let gate_length = reader.float(&GATE_LENGTH)?.unwrap_or(DEFAULT_GATE_LENGTH);

        let pattern = parse::configured_pattern(config.get("pattern"))
            .map_err(|error| error.refused_by(&reader))?;

        let cells = Arc::new(ControlCells::new(controls::defaults()));
        cells.publish(controls::ROOT_NOTE, RtValue::I32(i32::from(root_note)));
        let step_count = step_count.min(controls::MAX_STEPS as usize) as i32;
        cells.publish(controls::STEP_COUNT, RtValue::I32(step_count));
        cells.publish(controls::GATE_LENGTH, RtValue::F32(gate_length));
        if let Some(seconds) = reader.float(&GRACE_DURATION)? {
            cells.publish(controls::GRACE_DURATION, RtValue::F32(seconds));
        }
        let surface = DeclaredSurface::new(controls::TABLE.clone(), cells.clone());
        surface.show_payload("pattern", controls::pattern_json(&pattern).into());
        apply_choices(&reader, &surface)?;
        let seq = StepSequencer::with_parts(sample_rate, cells, Shared::new(pattern));

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(seq)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(surface)),
            sink: None,
        })
    }
}
