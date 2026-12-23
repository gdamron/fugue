//! Builds a cell sequencer from its config.

use super::*;
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{or_warn, ConfigKey, ConfigReader};
use crate::modules::step_sequencer::voice_controls::{
    GATE_LENGTH_KEY, GRACE_DURATION_KEY, GRACE_PLACEMENT_KEY, MODE_KEY, ROOT_NOTE_KEY,
    STEP_COUNT_KEY,
};

/// Factory for constructing cell sequencers from configuration. `cells` is an
/// array of cells, each an array of steps as a step sequencer's `pattern` is;
/// the other keys are the controls, and `start_cell`.
pub struct CellSequencerFactory;

const TYPE_ID: &str = "cell_sequencer";
// `start_cell` is the authored spelling of the initial cell. `select_cell` is
// the control's key, which an authored selection records and which wins as
// the later write: a saved document starts on the cell its author selected.
const START_CELL_KEY: ConfigKey = ConfigKey::int::<usize>("start_cell");
const SELECT_CELL_KEY: ConfigKey = ConfigKey::int::<usize>("select_cell");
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
                ("reset", "Gate: a rising edge silences the note, goes back to step 0 of the cell, which the next clock edge plays, and lets a one_shot bank play on"),
                ("next_cell", "Gate: a rising edge selects the next cell, wrapping to the first"),
                ("previous_cell", "Gate: a rising edge selects the previous cell, wrapping to the last"),
                ("select_cell", "The cell to play, from 0, as a steady value; while connected it replaces the control"),
                ("wait_for_cycle_end", "Above 0.5, a cell change waits for the cycle to end; while connected it replaces the control"),
            ],
            outputs: &[
                ("frequency", "Pitch of the current note in Hz, for an oscillator's frequency; 0 during a rest"),
                ("gate", "Gate held while a note sounds: for gate_length of its step, and on through held steps; low on a rest"),
                ("velocity", "The latest note's velocity, 0 to 1, set as its gate rises"),
                ("step", "The current step's number, from 0"),
                ("cell", "The number of the cell playing, from 0"),
                ("ended", "Gate that rises when a one_shot bank finishes and stays high until reset, a selection of another cell or a switch to loop"),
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
        let start_cell = match reader.int::<usize>(&SELECT_CELL_KEY)? {
            Some(cell) => cell,
            None => reader.int::<usize>(&START_CELL_KEY)?.unwrap_or(0),
        };
        let bank = parse::configured_bank(config.get("cells"))
            .map_err(|error| error.refused_by(&reader))?;

        let controls = Arc::new(ControlCells::new(TABLE.defaults()));
        let surface = DeclaredSurface::new(TABLE.clone(), controls.clone());
        if let Some(count) = reader.int::<usize>(&STEP_COUNT_KEY)? {
            controls.publish(STEP_COUNT, RtValue::I32(count.min(MAX_STEPS) as i32));
        }
        for (key, control) in [
            (WAIT_FOR_CYCLE_END_KEY, WAIT_FOR_CYCLE_END),
            (FOLLOW_CELL_LENGTH_KEY, FOLLOW_CELL_LENGTH),
        ] {
            if let Some(flag) = or_warn(reader.boolean(&key)) {
                controls.publish(control, RtValue::Bool(flag));
            }
        }
        if let Some(scale) = reader.float(&GRACE_VELOCITY_KEY)? {
            controls.publish(GRACE_VELOCITY, RtValue::F32(scale));
        }
        SHARED.configure(&reader, &controls, &surface)?;
        surface.show_payload("cells", table::bank_json(&bank).into());
        let seq = CellSequencer::with_parts(sample_rate, controls, Shared::new(bank), start_cell);

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(seq)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(surface)),
            sink: None,
        })
    }
}
