//! Memory: holds a number until told otherwise.
//!
//! When `store` rises, `stored` takes what `value` carries on that sample and
//! keeps it, whatever `value` does next. When `reset` rises it goes back to
//! `start_value`, and a `reset` wins over a `store` on the same sample. With
//! only `store` wired, `stored` goes from 0 to 1 the first time it rises and
//! stays there: something happened, once. `store` and `reset` are controls
//! too, so a person, a script or a schedule can fire them by name.
//!
//! `stored` can be wired back into `value`. The loop hears what is held
//! before each sample (see [`Module::held_output`]), so a [`curve`] that adds
//! 1 makes a counter, as far as its last point, and one that swaps 0 and 1 a
//! toggle:
//!
//! ```json
//! { "modules": [
//!     { "id": "bars", "type": "memory" },
//!     { "id": "one_more", "type": "curve", "config": { "points": [[0, 1], [1000, 1001]] } }
//!   ],
//!   "connections": [
//!     { "from": "clock", "from_port": "beat_d4", "to": "bars", "to_port": "store" },
//!     { "from": "bars", "from_port": "stored", "to": "one_more", "to_port": "value" },
//!     { "from": "one_more", "from_port": "value", "to": "bars", "to_port": "value" }
//!   ] }
//! ```
//!
//! `stored` steps from one value to the next in one sample. Wired straight
//! to a level, that is a click. To bring a layer in, let `stored` hold an
//! [`adsr`]'s gate, and the layer fades in over its attack, and out over its
//! release after a `reset`:
//!
//! ```json
//! { "modules": [
//!     { "id": "arrived", "type": "memory" },
//!     { "id": "fade", "type": "adsr", "config": { "attack": 4, "sustain": 1, "release": 4 } },
//!     { "id": "layer", "type": "vca" }
//!   ],
//!   "connections": [
//!     { "from": "arrived", "from_port": "stored", "to": "fade", "to_port": "gate" },
//!     { "from": "fade", "from_port": "envelope", "to": "layer", "to_port": "level" }
//!   ] }
//! ```
//!
//! What it holds is not part of the document: a piece loads with every
//! memory at its `start_value`. An edit that leaves the module's own entry
//! alone leaves what it holds alone, except that editing the definition of a
//! development can build the memories inside it again.
//!
//! What is fired by name while the piece is paused lands on one sample as it
//! resumes: two stores are one, and a reset wins over a store.
//!
//! [`curve`]: super::curve
//! [`adsr`]: super::adsr

use std::sync::Arc;

use crate::control_request::{
    apply_held, ControlCells, ControlIndex, ControlTable, Refusal, RtValue,
};
use crate::factory::{start_floats, ModuleBuildResult, ModuleFactory};
use crate::module_config::{ConfigKey, ConfigReader};
use crate::{InputBounds, Module, Ports, Skip};

use self::controls::{LIMIT, RESET, STORE, STORED, TABLE, VALUE};
use super::ports::{rises, InputPorts, OutputPorts};

mod controls;
#[cfg(test)]
mod tests;

const TYPE_ID: &str = "memory";
const INPUTS: [&str; 3] = ["value", "store", "reset"];
const OUTPUTS: [&str; 1] = ["stored"];
const VALUE_IN: usize = 0;
const STORE_IN: usize = 1;
const RESET_IN: usize = 2;

const VALUE_KEY: ConfigKey = ConfigKey::float("value");
/// What `stored` starts at and `reset` returns to: read once, as it is built.
const START_VALUE_KEY: ConfigKey = ConfigKey::float("start_value");

/// Factory for constructing [`Memory`] modules.
pub struct MemoryFactory;

impl ModuleFactory for MemoryFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[
                ("value", "What the next store remembers, instead of the value control"),
                ("store", "Gate: as it rises, remembers the value on that sample"),
                ("reset", "Gate: as it rises, goes back to start_value; wins over a store on the same sample"),
            ],
            outputs: &[(
                "stored",
                "What it remembers: start_value (0 by default) until the first store. It steps, so fade a level through an adsr or a follower",
            )],
        }
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        &[VALUE_KEY, START_VALUE_KEY]
    }

    fn build(
        &self,
        _sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let start = reader.float(&START_VALUE_KEY)?.unwrap_or(0.0);
        let (cells, surface) = start_floats(&TABLE, &reader, &[VALUE_KEY])?;
        let memory = Memory::with_cells(start, cells);
        Ok(ModuleBuildResult::module(memory).with_controls(surface))
    }
}

/// What firing a control asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fired {
    #[default]
    Nothing,
    Store,
    Reset,
}

/// Holds a number until told otherwise.
///
/// # Inputs
/// - `value`: what a store takes, instead of the control
/// - `store`: takes `value` as it rises above 0.5; one that is high on the
///   first sample rises there. A value that is not finite is not taken
/// - `reset`: goes back to `start_value` as it rises
///
/// # Outputs
/// - `stored`: the number held
///
/// # Controls
/// - `value`: what a store takes with nothing connected (default 1)
/// - `store`, `reset`: the same moments, fired by name
/// - `stored`: the number held, read-only
///
/// # Config
/// - `value`, and `start_value` (default 0)
pub struct Memory {
    value: f32,
    start: f32,
    held: f32,
    /// What the writes applied together ask for, until they finish.
    fired: Fired,
    /// What finished writes still ask of the next sample: a store, of a wire
    /// into `value` not heard yet, or a reset, over a `store` rising there.
    due: Fired,
    /// `store` and `reset` on the last sample.
    before: [f32; 2],
    cells: Arc<ControlCells>,
    inputs: InputPorts<{ INPUTS.len() }>,
    outputs: OutputPorts<1>,
}

impl Memory {
    /// A memory holding `start`, its controls at what `cells` hold.
    fn with_cells(start: f32, cells: Arc<ControlCells>) -> Self {
        let mut memory = Self {
            value: 1.0,
            start,
            held: start,
            fired: Fired::Nothing,
            due: Fired::Nothing,
            before: [0.0; 2],
            cells,
            inputs: InputPorts::new(),
            outputs: OutputPorts::new([start]),
        };
        apply_held(&mut memory, &[]);
        memory.publish_stored();
        memory
    }

    #[inline]
    fn hold(&mut self, value: f32) {
        if value.is_finite() {
            self.held = value;
        }
    }

    #[inline]
    fn publish_stored(&self) {
        self.cells.publish(STORED, RtValue::F32(self.held));
    }
}

impl Module for Memory {
    fn name(&self) -> &str {
        "Memory"
    }

    fn process(&mut self, frames: usize) -> bool {
        self.finish_events();
        let mut due = std::mem::take(&mut self.due);
        for i in 0..frames {
            let (store, reset) = (self.inputs.at(STORE_IN, i), self.inputs.at(RESET_IN, i));
            if rises(store, self.before[0]) || due == Fired::Store {
                self.hold(self.inputs.patched(VALUE_IN, i).unwrap_or(self.value));
            }
            if rises(reset, self.before[1]) || due == Fired::Reset {
                self.held = self.start;
            }
            due = Fired::Nothing;
            self.before = [store, reset];
            self.outputs.set(i, [self.held]);
        }
        self.publish_stored();
        true
    }

    /// A store takes the `value` control as it was written for it. What a
    /// wire into `value` carries is known only as the next sample plays.
    fn finish_events(&mut self) {
        self.due = match std::mem::take(&mut self.fired) {
            Fired::Nothing => return,
            Fired::Store if self.inputs.connected(VALUE_IN) => Fired::Store,
            Fired::Store => {
                self.hold(self.value);
                Fired::Nothing
            }
            Fired::Reset => {
                self.held = self.start;
                Fired::Reset
            }
        };
        self.publish_stored();
    }

    fn held_output(&self, _output: usize) -> Option<f32> {
        Some(self.held)
    }

    /// Unplugged, `value` yields to the control at once: gliding there would
    /// leave numbers nobody asked for to be stored on the way.
    fn input_rest(&self, index: usize) -> Option<f32> {
        (index != VALUE_IN).then_some(0.0)
    }

    /// What it holds changes only as `store` or `reset` does.
    fn skip(&self, _inputs: &dyn InputBounds) -> Skip {
        match (self.fired, self.due) {
            (Fired::Nothing, Fired::Nothing) => Skip::Still(1 << STORE_IN | 1 << RESET_IN),
            _ => Skip::Never,
        }
    }

    /// Holding 0, it is silent until a store, or a reset to another value.
    fn silent_while(&self, _output: usize) -> Option<Ports> {
        let resets = if self.start == 0.0 { 0 } else { 1 << RESET_IN };
        let still = self.skip(&crate::Unbounded) != Skip::Never;
        (self.held == 0.0 && still).then_some(1 << STORE_IN | resets)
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

    fn set_input_connected(&mut self, index: usize, connected: bool) {
        self.inputs.set_connected(index, connected);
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
            (VALUE, RtValue::F32(value)) => {
                self.value = value.clamp(-LIMIT, LIMIT);
                return Ok(RtValue::F32(self.value));
            }
            (STORE, RtValue::Bool(fire)) => {
                if fire && self.fired != Fired::Reset {
                    self.fired = Fired::Store;
                }
            }
            (RESET, RtValue::Bool(fire)) => {
                if fire {
                    self.fired = Fired::Reset;
                }
            }
            _ => return Err(Refusal::Unsupported),
        }
        Ok(RtValue::Bool(false))
    }
}
