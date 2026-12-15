//! The struck string's interface, its strike and its settings.

use super::*;
use crate::traits::ControlKind;

const RATE: u32 = 48_000;
const BLOCK: usize = 128;

/// A struck string built from `config`.
fn strings(config: serde_json::Value) -> Box<dyn Module> {
    let built = StruckStringFactory.build(RATE, &config).unwrap();
    match built.module {
        GraphModule::Module(module) => module,
        _ => unreachable!(),
    }
}

/// `frames` of `audio` and `impact` from `module`, in blocks of `block`;
/// `feed` fills the inputs of the block starting at frame `n`.
fn play(
    module: &mut dyn Module,
    frames: usize,
    block: usize,
    mut feed: impl FnMut(&mut dyn Module, usize, usize),
) -> (Vec<f32>, Vec<f32>) {
    let (mut audio, mut impact) = (Vec::new(), Vec::new());
    let mut n = 0;
    while n < frames {
        let len = block.min(frames - n);
        feed(module, n, len);
        module.process(len);
        audio.extend_from_slice(&module.output_block(0)[..len]);
        impact.extend_from_slice(&module.output_block(1)[..len]);
        n += len;
    }
    (audio, impact)
}

/// Holds input `port` at `value`, patched.
fn hold(module: &mut dyn Module, port: usize, value: f32) {
    module.input_block_mut(port).fill(value);
    module.set_input_connected(port, true);
}

/// A gate high over frames `[on, off)` and every `strikes` frame after,
/// low for one frame at each.
fn gate(module: &mut dyn Module, n: usize, len: usize, on: usize, off: usize) {
    module.set_input_connected(GATE_IN, true);
    let block = module.input_block_mut(GATE_IN);
    for (i, x) in block[..len].iter_mut().enumerate() {
        *x = if (on..off).contains(&(n + i)) {
            1.0
        } else {
            0.0
        };
    }
}

/// A held C4 at `config`, struck at frame 0, for `frames`.
fn held(config: serde_json::Value, frames: usize) -> Vec<f32> {
    let mut module = strings(config);
    play(&mut *module, frames, BLOCK, |m, n, len| {
        gate(m, n, len, 0, frames)
    })
    .0
}

#[test]
fn it_declares_its_interface() {
    let module = strings(serde_json::json!({}));
    assert_eq!(
        module.inputs(),
        [
            "frequency",
            "gate",
            "velocity",
            "hardness",
            "weight",
            "position",
            "stiffness",
            "detune",
            "bridge"
        ]
    );
    assert_eq!(module.outputs(), ["audio", "impact"]);
    let controls = module.controls();
    let keys: Vec<&str> = controls.iter().map(|c| c.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "frequency",
            "velocity",
            "hardness",
            "weight",
            "position",
            "stiffness",
            "string_count",
            "detune",
            "decay",
            "brightness",
            "mute",
            "release",
            "level"
        ]
    );
    let number = |key: &str| match &controls.iter().find(|c| c.key == key).unwrap().kind {
        ControlKind::Number { min, max, hints } => (*min, *max, hints.unit.clone()),
        _ => panic!("{key} is a number"),
    };
    for control in &controls {
        let (min, max, _) = number(&control.key);
        assert!(min < max, "{} has a range", control.key);
        assert!(
            !control.description.is_empty(),
            "{} says what it is",
            control.key
        );
    }
    let unit = |key: &str| number(key).2;
    assert_eq!(unit("frequency").as_deref(), Some("Hz"));
    assert_eq!(unit("detune").as_deref(), Some("cents"));
    assert_eq!(unit("release").as_deref(), Some("s"));
}

#[test]
fn an_unusable_velocity_gives_way_to_the_control() {
    let by_control = held(serde_json::json!({ "velocity": 0.3 }), 4_800);
    for velocity in [0.3, 0.0, -1.0, f32::NAN] {
        let mut module = strings(serde_json::json!({ "velocity": 0.3 }));
        let (audio, _) = play(&mut *module, 4_800, BLOCK, |m, n, len| {
            gate(m, n, len, 0, 4_800);
            hold(m, VELOCITY_IN, velocity);
        });
        assert_eq!(audio, by_control, "velocity input {velocity}");
    }
}

#[test]
fn a_patched_setting_overrides_its_control() {
    let settings = [
        ("hardness", HARDNESS_IN, 0.8),
        ("weight", WEIGHT_IN, 0.2),
        ("position", POSITION_IN, 0.3),
        ("stiffness", STIFFNESS_IN, 0.9),
        ("detune", DETUNE_IN, 7.0),
        ("frequency", FREQUENCY_IN, 330.0),
    ];
    for (key, port, value) in settings {
        let by_control = held(serde_json::json!({ key: value }), 4_800);
        let mut module = strings(serde_json::json!({}));
        let (audio, _) = play(&mut *module, 4_800, BLOCK, |m, n, len| {
            gate(m, n, len, 0, 4_800);
            hold(m, port, value);
        });
        assert_eq!(audio, by_control, "{key}");
    }
}

#[test]
fn what_the_strike_reads_waits_for_the_next_strike() {
    let config = serde_json::json!({ "frequency": 196.0 });
    // Struck at 0, again at 0.25 s (one frame low before it).
    let again = 12_000;
    let reference = {
        let mut module = strings(config.clone());
        play(&mut *module, 24_000, BLOCK, |m, n, len| {
            gate(m, n, len, 0, again - 1);
            if n >= again - 1 {
                gate(m, n, len, again, 24_000);
            }
        })
        .0
    };
    let writes = [
        ("hardness", 1.0),
        ("weight", 1.0),
        ("position", 0.5),
        ("stiffness", 1.0),
        ("detune", 20.0),
        ("string_count", 1.0),
    ];
    for (key, value) in writes {
        let mut module = strings(config.clone());
        let (audio, _) = play(&mut *module, 24_000, BLOCK, |m, n, len| {
            if n == 2_560 {
                m.set_control(key, value).unwrap();
            }
            gate(m, n, len, 0, again - 1);
            if n >= again - 1 {
                gate(m, n, len, again, 24_000);
            }
        });
        assert_eq!(
            audio[..again],
            reference[..again],
            "{key} left the note alone"
        );
        assert_ne!(
            audio[again..],
            reference[again..],
            "{key} reached the next strike"
        );
    }
}

#[test]
fn mute_at_zero_changes_nothing() {
    assert_eq!(
        held(serde_json::json!({ "mute": 0.0 }), 9_600),
        held(serde_json::json!({}), 9_600)
    );
}
