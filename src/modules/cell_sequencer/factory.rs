//! Builds a cell sequencer from its config.

use super::*;
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{or_warn, ConfigKey, ConfigReader};
use crate::modules::step_sequencer::factory::{
    apply_choices, GRACE_PLACEMENT as GRACE_PLACEMENT_KEY, MODE as MODE_KEY,
};

/// Factory for constructing cell sequencers from configuration. `cells` is an
/// array of cells, each an array of steps as a step sequencer's `pattern` is;
/// the other keys are the controls, and `start_cell`.
pub struct CellSequencerFactory;

const TYPE_ID: &str = "cell_sequencer";
const ROOT_NOTE_KEY: ConfigKey = ConfigKey::int::<u8>("root_note");
const STEP_COUNT_KEY: ConfigKey = ConfigKey::int::<usize>("step_count");
const GATE_LENGTH_KEY: ConfigKey = ConfigKey::float("gate_length");
// `start_cell` is the authored spelling of the initial cell. `select_cell` is
// the control's key, which an authored selection records and which wins as
// the later write: a saved document starts on the cell its author selected.
const START_CELL_KEY: ConfigKey = ConfigKey::int::<usize>("start_cell");
const SELECT_CELL_KEY: ConfigKey = ConfigKey::int::<usize>("select_cell");
const GRACE_DURATION_KEY: ConfigKey = ConfigKey::float("grace_duration");
const GRACE_VELOCITY_KEY: ConfigKey = ConfigKey::float("grace_velocity");
const WAIT_FOR_CYCLE_END_KEY: ConfigKey = ConfigKey::boolean("wait_for_cycle_end");
const FOLLOW_CELL_LENGTH_KEY: ConfigKey = ConfigKey::boolean("follow_cell_length");

impl ModuleFactory for CellSequencerFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[
                ("clock", "Gate: each rising edge moves to the next step (from a clock's beat, say)"),
                ("reset", "Gate: a rising edge silences the note, goes back to step 0 of the cell, and lets a one_shot bank play on"),
                ("next_cell", "Gate: a rising edge selects the next cell, wrapping to the first"),
                ("previous_cell", "Gate: a rising edge selects the previous cell, wrapping to the last"),
                ("select_cell", "The cell to play, from 0, as a steady value; while connected it replaces the control"),
                ("wait_for_cycle_end", "Above 0.5, a cell change waits for the cycle to end; while connected it replaces the control"),
            ],
            outputs: &[
                ("frequency", "Pitch of the current note in Hz, for an oscillator's frequency; 0 during a rest"),
                ("gate", "Gate held while a note sounds: for gate_length of its step, and on through held steps; low on a rest"),
                ("velocity", "Velocity of the latest note, 0 to 1"),
                ("step", "The current step's number, from 0"),
                ("cell", "The number of the cell playing, from 0"),
                ("ended", "Gate that rises when a one_shot bank finishes and stays high until reset, a cell selection or a switch to loop"),
            ],
        }
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const {
            &[
                ROOT_NOTE_KEY,
                STEP_COUNT_KEY,
                GATE_LENGTH_KEY,
                START_CELL_KEY,
                SELECT_CELL_KEY,
                GRACE_DURATION_KEY,
                GRACE_VELOCITY_KEY,
                WAIT_FOR_CYCLE_END_KEY,
                ConfigKey::json("cells"),
                FOLLOW_CELL_LENGTH_KEY,
                MODE_KEY,
                GRACE_PLACEMENT_KEY,
            ]
        }
    }

    fn stored_notes(&self) -> Option<crate::StoredNotes> {
        Some(part::stored_notes())
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let root_note = reader
            .int::<u8>(&ROOT_NOTE_KEY)?
            .unwrap_or(DEFAULT_ROOT_NOTE);
        let step_count = reader
            .int::<usize>(&STEP_COUNT_KEY)?
            .unwrap_or(DEFAULT_STEPS);
        let gate_length = reader
            .float(&GATE_LENGTH_KEY)?
            .unwrap_or(DEFAULT_GATE_LENGTH);
        let start_cell = match reader.int::<usize>(&SELECT_CELL_KEY)? {
            Some(cell) => cell,
            None => reader.int::<usize>(&START_CELL_KEY)?.unwrap_or(0),
        };
        let bank = parse::configured_bank(config.get("cells"))
            .map_err(|error| error.refused_by(&reader))?;

        let cells = Arc::new(ControlCells::new(table::defaults()));
        cells.publish(ROOT_NOTE, RtValue::I32(i32::from(root_note)));
        let step_count = step_count.min(MAX_STEPS) as i32;
        cells.publish(STEP_COUNT, RtValue::I32(step_count));
        cells.publish(GATE_LENGTH, RtValue::F32(gate_length));
        for (key, control) in [
            (WAIT_FOR_CYCLE_END_KEY, WAIT_FOR_CYCLE_END),
            (FOLLOW_CELL_LENGTH_KEY, FOLLOW_CELL_LENGTH),
        ] {
            if let Some(flag) = or_warn(reader.boolean(&key)) {
                cells.publish(control, RtValue::Bool(flag));
            }
        }
        if let Some(seconds) = reader.float(&GRACE_DURATION_KEY)? {
            cells.publish(GRACE_DURATION, RtValue::F32(seconds));
        }
        if let Some(scale) = reader.float(&GRACE_VELOCITY_KEY)? {
            cells.publish(GRACE_VELOCITY, RtValue::F32(scale));
        }
        let surface = DeclaredSurface::new(TABLE.clone(), cells.clone());
        surface.show_payload("cells", table::bank_json(&bank).into());
        apply_choices(&reader, &surface)?;
        let seq = CellSequencer::with_parts(sample_rate, cells, Shared::new(bank), start_cell);

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(seq)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(surface)),
            sink: None,
        })
    }
}
