//! Building a step sequencer from its config.

use super::voice_controls::{
    GATE_LENGTH_KEY, GRACE_DURATION_KEY, GRACE_PLACEMENT_KEY, MODE_KEY, ROOT_NOTE_KEY,
    STEP_COUNT_KEY,
};
use super::*;
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{ConfigKey, ConfigReader};
use crate::payload::Shared;

/// Factory for constructing StepSequencer modules from configuration.
///
/// # Configuration Options
///
/// - `root_note` (u8): Root MIDI note added to step values (default: 48, C3)
/// - `step_count` (usize): Number of steps in pattern (default: 16)
/// - `gate_length` (f32): Default gate length ratio 0.0-1.0 (default: 0.5)
/// - `mode` (string): `"loop"` (default) or `"one_shot"` (play once, fire `ended`)
/// - `grace_duration` (f32): Seconds per grace note (default: 0.06)
/// - `grace_placement` (string): `"before"` (default) the beat or `"on_beat"`
/// - `pattern` (array): Array of step objects, or the same array as JSON text
///   (the form a written `pattern` control records)
///
/// # Step Object Format
///
/// ```json
/// { "note": 0, "gate_length": 0.8 }  // Note with custom gate length
/// { "note": 7, "velocity": 0.5 }      // Velocity on the `velocity` output
/// { "note": 7 }               // Note with default gate length
/// { "note": 5, "grace": [7] } // Grace notes, offsets like `note`, before it
/// { "held": true }            // The note before goes on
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
                ROOT_NOTE_KEY,
                STEP_COUNT_KEY,
                GATE_LENGTH_KEY,
                GRACE_DURATION_KEY,
                ConfigKey::json("pattern"),
                MODE_KEY,
                GRACE_PLACEMENT_KEY,
            ]
        }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let pattern = parse::configured_pattern(config.get("pattern"))
            .map_err(|error| error.refused_by(&reader))?;

        let cells = Arc::new(ControlCells::new(controls::defaults()));
        let surface = DeclaredSurface::new(TABLE.clone(), cells.clone());
        if let Some(count) = reader.int::<usize>(&STEP_COUNT_KEY)? {
            let count = count.min(MAX_STEPS as usize) as i32;
            cells.publish(STEP_COUNT, RtValue::I32(count));
        }
        SHARED.configure(&reader, &cells, &surface)?;
        surface.show_payload("pattern", controls::pattern_json(&pattern).into());
        let seq = StepSequencer::with_parts(sample_rate, cells, Shared::new(pattern));

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(seq)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(surface)),
            sink: None,
        })
    }
}
