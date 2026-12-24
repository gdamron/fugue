//! What the ports of the filter, granular, resonator, macro oscillator and
//! struck string promise: their names and order, the words for a port that
//! isn't there, and what an unpatched input gives way to.

use crate::factory::GraphModule;
use crate::{Module, ModuleRegistry, MAX_BLOCK};

const RATE: u32 = 48_000;
const HOST: usize = 64;
const BLOCKS: usize = 60;

/// An input port: a value unlike what plays without it, whether that value
/// goes unheard while nothing is patched, and what a cable fades from.
struct In(&'static str, f32, Unpatched, Option<f32>);

#[derive(Clone, Copy, PartialEq)]
enum Unpatched {
    Unheard,
    Heard,
}
use Unpatched::{Heard, Unheard};

struct Case {
    module: &'static str,
    config: &'static str,
    inputs: &'static [In],
    outputs: &'static [&'static str],
    /// The input pulsed throughout, so there is a sound to change.
    pulsed: &'static str,
}

const CASES: [Case; 5] = [
    Case {
        module: "filter",
        config: r#"{ "cutoff": 800.0, "resonance": 0.25 }"#,
        inputs: &[
            In("audio", 0.5, Heard, Some(0.0)),
            In("cutoff", 3000.0, Unheard, Some(800.0)),
            In("cutoff_mod", 0.5, Heard, Some(0.0)),
            In("resonance", 0.75, Unheard, Some(0.25)),
        ],
        outputs: &["audio"],
        pulsed: "audio",
    },
    Case {
        module: "granular",
        config: r#"{ "buffer_length": 0.05, "position": 0.0, "density": 0.9, "sync": true }"#,
        inputs: &[
            In("audio_left", 0.5, Heard, Some(0.0)),
            In("audio_right", 0.5, Unheard, None),
            In("trigger", 1.0, Heard, Some(0.0)),
            In("clock", 1.0, Unheard, None),
        ],
        outputs: &["audio_left", "audio_right"],
        pulsed: "audio_left",
    },
    Case {
        module: "resonator",
        config: r#"{ "frequency": 330.0, "damping": 0.75 }"#,
        inputs: &[
            In("audio", 0.5, Unheard, Some(0.0)),
            In("frequency", 500.0, Unheard, Some(330.0)),
            In("strum", 1.0, Heard, Some(0.0)),
            In("damping", 0.1, Unheard, Some(0.75)),
        ],
        outputs: &["odd", "even", "audio"],
        pulsed: "strum",
    },
    Case {
        module: "macro_oscillator",
        config: r#"{ "frequency": 330.0, "frequency_mod_depth": 100.0 }"#,
        inputs: &[
            In("frequency", 500.0, Unheard, Some(330.0)),
            In("frequency_mod", 0.5, Unheard, Some(0.0)),
            In("trigger", 1.0, Heard, Some(0.0)),
            In("level", 0.5, Unheard, None),
        ],
        outputs: &["audio", "aux"],
        pulsed: "trigger",
    },
    Case {
        module: "struck_string",
        config: r#"{ "frequency": 330.0, "hardness": 0.25, "weight": 0.75,
            "position": 0.125, "stiffness": 0.75, "detune": 0.25 }"#,
        inputs: &[
            In("frequency", 500.0, Unheard, Some(330.0)),
            In("gate", 1.0, Heard, Some(0.0)),
            In("velocity", 1.0, Unheard, Some(0.0)),
            In("hardness", 0.75, Unheard, Some(0.25)),
            In("weight", 0.25, Unheard, Some(0.75)),
            In("position", 0.25, Unheard, Some(0.125)),
            In("stiffness", 0.25, Unheard, Some(0.75)),
            In("detune", 1.0, Unheard, Some(0.25)),
            In("bridge", 0.5, Unheard, Some(0.0)),
        ],
        outputs: &["audio", "impact"],
        pulsed: "gate",
    },
];

impl Case {
    fn build(&self) -> Box<dyn Module + Send> {
        let config: serde_json::Value = serde_json::from_str(self.config).unwrap();
        let built = ModuleRegistry::default().build(self.module, RATE, &config);
        match built.unwrap().module {
            GraphModule::Module(module) => module,
            GraphModule::Sink(_) => panic!("{} is a sink", self.module),
        }
    }

    /// Every output, one after the other, with `port` holding its value,
    /// patched or not.
    fn render(&self, held: Option<(usize, bool)>) -> Vec<f32> {
        let mut module = self.build();
        let pulsed = self.inputs.iter().position(|port| port.0 == self.pulsed);
        let pulsed = pulsed.unwrap();
        module.set_input_connected(pulsed, true);
        if let Some((index, patched)) = held {
            let In(name, value, ..) = self.inputs[index];
            module.set_input(name, value).unwrap();
            module.set_input_connected(index, patched);
        }
        let mut heard = vec![Vec::new(); self.outputs.len()];
        for block in 0..BLOCKS {
            if held.is_none_or(|(index, _)| index != pulsed) {
                let high = block % 20 < 10;
                module
                    .input_block_mut(pulsed)
                    .fill(f32::from(u8::from(high)));
            }
            module.process(HOST);
            for (output, heard) in heard.iter_mut().enumerate() {
                heard.extend_from_slice(&module.output_block(output)[..HOST]);
            }
        }
        heard.concat()
    }
}

#[test]
fn ports_are_listed_in_order_and_found_by_name_and_index() {
    for case in &CASES {
        let mut module = case.build();
        let names: Vec<_> = case.inputs.iter().map(|port| port.0).collect();
        assert_eq!(module.inputs(), names, "{}", case.module);
        assert_eq!(module.outputs(), case.outputs, "{}", case.module);
        for (index, In(name, value, _, rest)) in case.inputs.iter().enumerate() {
            let at = format!("{} {name}", case.module);
            assert_eq!(module.input_rest(index), *rest, "{at}");
            assert_eq!(*module.input_block_mut(index), [0.0; MAX_BLOCK], "{at}");
            module.set_input(name, *value).unwrap();
            assert_eq!(*module.input_block_mut(index), [*value; MAX_BLOCK], "{at}");
        }
        let last = case.inputs.len() - 1;
        module.input_block_mut(last + 1)[3] = 0.375;
        assert_eq!(module.input_block_mut(last)[3], 0.375, "{}", case.module);
        module.set_input_connected(last + 1, true);
    }
}

#[test]
fn outputs_are_silent_until_played_then_read_their_first_frame() {
    for case in &CASES {
        let mut module = case.build();
        for (index, name) in case.outputs.iter().enumerate() {
            assert_eq!(*module.output_block(index), [0.0; MAX_BLOCK]);
            assert_eq!(module.get_output(name), Ok(0.0));
        }
        module.set_input(case.pulsed, 1.0).unwrap();
        let mut sounded = vec![false; case.outputs.len()];
        for _ in 0..100 * HOST {
            module.process(1);
            for (index, name) in case.outputs.iter().enumerate() {
                let first = module.output_block(index)[0];
                assert_eq!(module.get_output(name), Ok(first), "{} {name}", case.module);
                sounded[index] |= first != 0.0;
            }
        }
        assert!(sounded.iter().all(|&s| s), "{} {sounded:?}", case.module);
        let last = case.outputs.len() - 1;
        assert_eq!(module.output_block(last + 1), module.output_block(last));
    }
}

#[test]
fn a_port_that_is_not_there_is_named_in_the_error() {
    for case in &CASES {
        let mut module = case.build();
        assert_eq!(
            module.set_input("nope", 1.0),
            Err("Unknown input port: nope".to_string())
        );
        assert_eq!(
            module.get_output("nope"),
            Err("Unknown output port: nope".to_string())
        );
    }
}

#[test]
fn an_unpatched_input_gives_way_to_what_plays_without_it() {
    for case in &CASES {
        let untouched = case.render(None);
        for (index, In(name, _, unpatched, _)) in case.inputs.iter().enumerate() {
            let at = format!("{} {name}", case.module);
            assert!(
                case.render(Some((index, true))) != untouched,
                "{at} patched"
            );
            let left_behind = case.render(Some((index, false)));
            assert_eq!(left_behind == untouched, *unpatched == Unheard, "{at}");
        }
    }
}
