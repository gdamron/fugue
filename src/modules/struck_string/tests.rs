//! The struck string's interface, its strike and its settings, its loop
//! cut and its rest.

use super::*;
use crate::factory::GraphModule;
use crate::traits::rest::{Skip, Unbounded};
use crate::traits::ControlKind;

pub(super) const RATE: u32 = 48_000;
pub(super) const BLOCK: usize = 128;

/// A struck string built from `config`.
pub(super) fn strings(config: serde_json::Value) -> Box<dyn Module> {
    let built = StruckStringFactory.build(RATE, &config).unwrap();
    match built.module {
        GraphModule::Module(module) => module,
        _ => unreachable!(),
    }
}

/// `frames` of `audio` and `impact` from `module`, in blocks of `block`;
/// `feed` fills the inputs of the block starting at frame `n`.
pub(super) fn play(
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
pub(super) fn hold(module: &mut dyn Module, port: usize, value: f32) {
    module.input_block_mut(port).fill(value);
    module.set_input_connected(port, true);
}

/// A gate high over frames `[on, off)` and every `strikes` frame after,
/// low for one frame at each.
pub(super) fn gate(module: &mut dyn Module, n: usize, len: usize, on: usize, off: usize) {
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

#[test]
fn nothing_sends_it_out_of_bounds() {
    let wild = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1.0e30,
        -1.0e30,
        0.0,
    ];
    let mut module = strings(serde_json::json!({ "string_count": 3 }));
    let mut seed = 1u32;
    let (audio, impact) = play(&mut *module, 48_000, 64, |m, n, len| {
        for port in 0..INPUTS.len() {
            if port == BRIDGE_IN {
                continue;
            }
            hold(m, port, wild[(n / 64 + port) % wild.len()]);
        }
        gate(m, n, len, n - n % 960, n - n % 960 + 480);
        let bridge = m.input_block_mut(BRIDGE_IN);
        for x in &mut bridge[..len] {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *x = (seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0;
        }
        m.set_input_connected(BRIDGE_IN, true);
    });
    assert!(audio.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
    assert!(impact.iter().all(|x| x.is_finite() && *x >= 0.0));
}

/// A C4 struck at frame 0, released at 0.3 s, with its own `audio` fed
/// back to its `bridge` at 0.05, run in pieces of `piece` frames as the
/// graph runs a loop through it: each piece played, then taken in.
fn looped(piece: usize) -> Vec<f32> {
    let mut module = strings(serde_json::json!({}));
    let cut = module.feedback_cut().unwrap().frames;
    assert!(piece <= cut);
    module.set_input_connected(BRIDGE_IN, true);
    let mut audio = Vec::new();
    let mut n = 0;
    while n < 38_400 {
        gate(&mut *module, n, piece, 0, 14_400);
        module.emit(piece);
        let out = module.output_block(0)[..piece].to_vec();
        for (i, x) in out.iter().enumerate() {
            module.input_block_mut(BRIDGE_IN)[i] = 0.05 * x;
        }
        module.absorb(piece);
        audio.extend_from_slice(&out);
        n += piece;
    }
    audio
}

#[test]
fn a_loop_through_the_bridge_plays_the_same_in_any_pieces() {
    let module = strings(serde_json::json!({}));
    let cut = module.feedback_cut().unwrap();
    assert_eq!(cut.absorbed, [BRIDGE_IN]);
    // The shortest way back from the bridge, at the top pitch.
    assert_eq!(cut.frames, 3);
    let whole = looped(cut.frames);
    assert_eq!(looped(1), whole);
    assert_eq!(looped(2), whole);
}

#[test]
fn a_damped_note_falls_to_exact_silence_and_rests() {
    let mut module = strings(serde_json::json!({}));
    // Struck, released at 0.2 s.
    let (audio, _) = play(&mut *module, 96_000, BLOCK, |m, n, len| {
        gate(m, n, len, 0, 9_600)
    });
    let last = audio.iter().rposition(|x| *x != 0.0).unwrap();
    assert!(
        last < 48_000,
        "silent {} s after the strike",
        last as f32 / 48_000.0
    );
    assert!(matches!(module.skip(&Unbounded), Skip::Exact(_)));
    assert!(module.tail().is_none());
}

#[test]
fn resting_moves_it_on_as_playing_would() {
    let strike_at = 120_000;
    let render = |rest: bool| {
        let mut module = strings(serde_json::json!({}));
        let (mut audio, _) = play(&mut *module, 96_000, BLOCK, |m, n, len| {
            gate(m, n, len, 0, 4_800)
        });
        if rest {
            assert!(matches!(module.skip(&Unbounded), Skip::Exact(_)));
            module.advance((strike_at - 96_000) as u64);
            audio.resize(strike_at, 0.0);
        } else {
            let (more, _) = play(&mut *module, strike_at - 96_000, BLOCK, |m, _, _| {
                m.input_block_mut(GATE_IN).fill(0.0)
            });
            audio.extend(more);
        }
        let (more, _) = play(&mut *module, 9_600, 100, |m, n, len| {
            gate(m, n, len, 0, 9_600)
        });
        audio.extend(more);
        audio
    };
    assert_eq!(render(true), render(false));
}

#[test]
fn an_undamped_tail_retires_into_silence() {
    let mut module = strings(serde_json::json!({ "release": 10.0 }));
    assert!(module.rings_down());
    play(&mut *module, 9_600, BLOCK, |m, n, len| {
        gate(m, n, len, 0, 4_800)
    });
    let tail = module.tail().expect("it rings");
    assert!(tail.level > 0.1 && tail.cleared.is_some());
    module.retire();
    let (audio, _) = play(&mut *module, BLOCK, BLOCK, |m, _, _| {
        m.input_block_mut(GATE_IN).fill(0.0)
    });
    assert!(audio.iter().all(|x| *x == 0.0));
    assert!(matches!(module.skip(&Unbounded), Skip::Exact(_)));
}
