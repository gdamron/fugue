//! Sustain-pedal gate module.
//!
//! Models a piano's damper pedal as a pure gate transformation, so pedal
//! behavior composes with any gate-consuming module instead of living inside
//! a particular envelope:
//!
//! - While the key is down (`gate` high), the output follows it.
//! - If the pedal is down when the key comes up, the dampers stay off: the
//!   output gate holds high and the note keeps evolving however its envelope
//!   evolves — a struck voice (envelope sustain level 0) rings out on its
//!   natural decay, a sustaining voice holds its plateau.
//! - When the pedal comes up with the key already up, the output falls and
//!   the envelope's release is the damper landing on the string.
//! - A re-strike while the pedal is holding the note forces the output low
//!   for exactly one sample, so a downstream envelope sees a fresh rising
//!   edge and retriggers. (A pedal pressed *after* a note released does not
//!   re-catch it.)
//!
//! # Inputs
//! - `gate`: The note gate (key down / key up)
//! - `pedal`: Sustain-pedal gate (>0.0 = dampers up)
//!
//! # Outputs
//! - `gate`: The transformed gate, suitable for an envelope's `gate` input
//!
//! # Example
//!
//! ```rust,ignore
//! // Inside a voice development: gate -> sustain -> envelope.
//! {
//!   "connections": [
//!     { "from": "sus", "from_port": "gate", "to": "env", "to_port": "gate" }
//!   ],
//!   "inputs": [
//!     { "name": "gate", "to": "sus", "to_port": "gate" },
//!     { "name": "pedal", "to": "sus", "to_port": "pedal" }
//!   ]
//! }
//! ```

use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::traits::rest::{Ports, Skip};
use crate::{InputBounds, Module};

use super::ports::{InputPorts, OutputPorts};

const INPUTS: [&str; 2] = ["gate", "pedal"];
const OUTPUTS: [&str; 1] = ["gate"];
const GATE_IN: usize = 0;
const PEDAL_IN: usize = 1;
/// `gate` and `pedal`, by bit.
const GATE: Ports = 1 << GATE_IN;
const PEDAL: Ports = 1 << PEDAL_IN;

/// Factory for constructing sustain modules. Takes no configuration.
pub struct SustainFactory;

impl ModuleFactory for SustainFactory {
    fn type_id(&self) -> &'static str {
        "sustain"
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[
                ("gate", "Gate held while the key is down (a note's gate)"),
                ("pedal", "Gate held while the sustain pedal is down"),
            ],
            outputs: &[(
                "gate",
                "Gate held while the key or the pedal holds the note, for an envelope's gate",
            )],
        }
    }

    fn build(
        &self,
        _sample_rate: u32,
        _config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(Sustain::new())),
            handles: Vec::new(),
            control_surface: None,
            sink: None,
        })
    }
}

/// Sustain-pedal gate transform. See the module docs.
pub struct Sustain {
    inputs: InputPorts<{ INPUTS.len() }>,
    outputs: OutputPorts<1>,
    /// The key has come up while the pedal was down: the note is being held
    /// by the pedal. Cleared by a re-strike or by the pedal coming up.
    held: bool,
    last_gate_high: bool,
    /// Whether the last sample played dipped for a re-strike: the next
    /// plays high whatever the inputs do.
    dipped: bool,
}

impl Sustain {
    /// A pedal gate with no key down and nothing held.
    pub fn new() -> Self {
        Self {
            inputs: InputPorts::new(),
            outputs: OutputPorts::new([0.0]),
            held: false,
            last_gate_high: false,
            dipped: false,
        }
    }
}

impl Default for Sustain {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for Sustain {
    fn name(&self) -> &str {
        "Sustain"
    }

    fn process(&mut self, frames: usize) -> bool {
        let (mut held, mut last_high, mut dipped) = (self.held, self.last_gate_high, self.dipped);
        let gates = &self.inputs.block(GATE_IN)[..frames];
        let pedals = &self.inputs.block(PEDAL_IN)[..frames];
        let outputs = &mut self.outputs.block_mut(0)[..frames];
        for ((&gate, &pedal), output) in gates.iter().zip(pedals).zip(outputs) {
            let (gate_high, pedal_high) = (gate > 0.0, pedal > 0.0);
            let gate_triggered = gate_high && !last_high;
            let gate_released = !gate_high && last_high;

            // A re-strike while the pedal is holding the note: force one
            // sample low so the downstream envelope retriggers.
            let dip = gate_triggered && held;
            if gate_triggered {
                held = false;
            }
            if gate_released && pedal_high {
                held = true;
            }
            if !pedal_high {
                // Pedal up (or never down): nothing is held. A note whose
                // key is still down is unaffected; a pedal-held note falls
                // to its release.
                held = false;
            }

            let high = !dip && (gate_high || held);
            *output = if high { 1.0 } else { 0.0 };
            last_high = gate_high;
            dipped = dip;
        }
        (self.held, self.last_gate_high, self.dipped) = (held, last_high, dipped);
        true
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

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(&OUTPUTS, port)
    }

    /// Its output holds while its inputs do: with no key down and no note
    /// held it stays low whatever the pedal does, until the gate rises; a
    /// key down holds it high until the gate falls (once a re-strike's
    /// one-sample dip is over); a note the pedal holds stays high while the
    /// gate stays low and the pedal down.
    fn skip(&self, _inputs: &dyn InputBounds) -> Skip {
        if self.dipped {
            // A re-strike's dip ended the block: the next sample rises.
            Skip::Never
        } else if self.held {
            Skip::Still(GATE | PEDAL)
        } else {
            Skip::Still(GATE)
        }
    }

    fn silent_while(&self, _output: usize) -> Option<Ports> {
        (!self.held && !self.last_gate_high).then_some(GATE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(sustain: &mut Sustain, samples: usize) {
        for _ in 0..samples {
            sustain.process(1);
        }
    }

    #[test]
    fn passes_gate_through_without_pedal() {
        let mut sustain = Sustain::new();
        sustain.set_input("gate", 1.0).unwrap();
        run(&mut sustain, 3);
        assert_eq!(sustain.get_output("gate").unwrap(), 1.0);
        sustain.set_input("gate", 0.0).unwrap();
        run(&mut sustain, 1);
        assert_eq!(sustain.get_output("gate").unwrap(), 0.0);
    }

    #[test]
    fn pedal_holds_gate_past_key_up() {
        let mut sustain = Sustain::new();
        sustain.set_input("pedal", 1.0).unwrap();
        sustain.set_input("gate", 1.0).unwrap();
        run(&mut sustain, 3);
        sustain.set_input("gate", 0.0).unwrap();
        run(&mut sustain, 10);
        assert_eq!(
            sustain.get_output("gate").unwrap(),
            1.0,
            "pedal-held note keeps its gate open"
        );

        // Pedal up with the key up: the gate falls.
        sustain.set_input("pedal", 0.0).unwrap();
        run(&mut sustain, 1);
        assert_eq!(sustain.get_output("gate").unwrap(), 0.0);
    }

    #[test]
    fn pedal_cycle_does_not_disturb_held_key() {
        let mut sustain = Sustain::new();
        sustain.set_input("gate", 1.0).unwrap();
        run(&mut sustain, 2);
        sustain.set_input("pedal", 1.0).unwrap();
        run(&mut sustain, 2);
        sustain.set_input("pedal", 0.0).unwrap();
        run(&mut sustain, 2);
        assert_eq!(
            sustain.get_output("gate").unwrap(),
            1.0,
            "a key that is still down is unaffected by the pedal"
        );
    }

    #[test]
    fn restrike_while_held_dips_for_one_sample() {
        let mut sustain = Sustain::new();
        sustain.set_input("pedal", 1.0).unwrap();
        sustain.set_input("gate", 1.0).unwrap();
        run(&mut sustain, 2);
        sustain.set_input("gate", 0.0).unwrap();
        run(&mut sustain, 2);
        assert_eq!(sustain.get_output("gate").unwrap(), 1.0, "held by pedal");

        // Re-strike: exactly one low sample, then high again.
        sustain.set_input("gate", 1.0).unwrap();
        sustain.process(1);
        assert_eq!(
            sustain.get_output("gate").unwrap(),
            0.0,
            "re-strike forces a one-sample release edge"
        );
        sustain.process(1);
        assert_eq!(sustain.get_output("gate").unwrap(), 1.0);
    }

    #[test]
    fn pedal_after_release_does_not_recatch() {
        let mut sustain = Sustain::new();
        sustain.set_input("gate", 1.0).unwrap();
        run(&mut sustain, 2);
        sustain.set_input("gate", 0.0).unwrap();
        run(&mut sustain, 2);
        assert_eq!(sustain.get_output("gate").unwrap(), 0.0);

        // Pressing the pedal after the note released does not bring it back.
        sustain.set_input("pedal", 1.0).unwrap();
        run(&mut sustain, 2);
        assert_eq!(sustain.get_output("gate").unwrap(), 0.0);
    }

    #[test]
    fn its_output_holds_while_its_inputs_do() {
        let mut sustain = Sustain::new();
        assert_eq!(sustain.skip(&crate::Unbounded), Skip::Still(GATE));
        sustain.set_input("gate", 1.0).unwrap();
        run(&mut sustain, 2);
        assert_eq!(sustain.skip(&crate::Unbounded), Skip::Still(GATE));
        // A note the pedal holds stays high while the key stays up and the
        // pedal down.
        sustain.set_input("pedal", 1.0).unwrap();
        sustain.set_input("gate", 0.0).unwrap();
        run(&mut sustain, 2);
        assert_eq!(sustain.skip(&crate::Unbounded), Skip::Still(GATE | PEDAL));
        assert_eq!(sustain.get_output("gate").unwrap(), 1.0);
        // A re-strike's dip on the last sample: the next sample rises.
        sustain.set_input("gate", 1.0).unwrap();
        run(&mut sustain, 1);
        assert_eq!(sustain.get_output("gate").unwrap(), 0.0);
        assert_eq!(sustain.skip(&crate::Unbounded), Skip::Never);
        run(&mut sustain, 1);
        assert_eq!(sustain.skip(&crate::Unbounded), Skip::Still(GATE));
    }

    #[test]
    fn invalid_ports_error() {
        let mut sustain = Sustain::new();
        assert!(sustain.set_input("invalid", 1.0).is_err());
        assert!(sustain.get_output("invalid").is_err());
    }
}
