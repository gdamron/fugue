//! What an instance playing voices builds, counted as core builds it.
//!
//! These numbers are the hosted screen's contract: fyug-product's hosted
//! server screens a document before building it, refusing one past its
//! limits on instances and exposed entries (4,096), and counts a
//! `voice_count` as below. Its `screen_voices` tests assert the pad's
//! counts, and its acceptance tests the wide voice's limit (six voices
//! load, seven are refused). A change to what the voices build changes
//! these, and the screen must change with them.

use serde_json::{json, Value};

use super::declared_tests::factory;
use super::starting_values::{ASSEMBLED, ASSEMBLED_SIZES};
use crate::ModuleFactory;

/// What building one instance built: every definition once, and in all
/// the instance itself plus each module of each definition (`instances`),
/// and each definition's inputs, outputs and controls (`exposed`).
#[derive(Debug, PartialEq)]
struct Counted {
    definitions: usize,
    instances: usize,
    exposed: usize,
}

/// Builds one instance of `definition` with `config`, counting what it built.
fn built(definition: &Value, config: Value) -> Counted {
    let before = ASSEMBLED.with(|count| count.get());
    ASSEMBLED_SIZES.with(|sizes| sizes.borrow_mut().clear());
    let instance = factory("voice", definition.clone()).build(48_000, &config);
    assert!(instance.is_ok(), "{config}: {:?}", instance.err());
    let sizes = ASSEMBLED_SIZES.with(|sizes| std::mem::take(&mut *sizes.borrow_mut()));
    Counted {
        definitions: ASSEMBLED.with(|count| count.get()) - before,
        instances: 1 + sizes.iter().map(|(modules, _)| modules).sum::<usize>(),
        exposed: sizes.iter().map(|(_, exposed)| exposed).sum(),
    }
}

fn pad_voice() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/voices/pad_voice.json"
    ))
    .unwrap()
}

/// A voice exposing 300 controls, the level and pan of each channel of
/// three 50-channel mixers, with frequency and gate in and audio out: six
/// modules, 303 entries.
fn wide_voice() -> Value {
    let mut modules = vec![
        json!({ "id": "osc", "type": "oscillator" }),
        json!({ "id": "env", "type": "adsr" }),
        json!({ "id": "vca", "type": "vca" }),
    ];
    let mut controls = Vec::new();
    for m in 0..3 {
        modules.push(json!({ "id": format!("mix{m}"), "type": "mixer",
                             "config": { "channel_count": 50 } }));
        for i in 0..50 {
            for control in ["level", "pan"] {
                controls.push(json!({ "name": format!("{control}_{m}_{i}"),
                                      "module": format!("mix{m}"),
                                      "control": format!("{control}.{i}") }));
            }
        }
    }
    json!({
        "version": "1.0.0",
        "modules": modules,
        "connections": [],
        "inputs": [
            { "name": "frequency", "to": "osc", "to_port": "frequency" },
            { "name": "gate", "to": "env", "to_port": "gate" }
        ],
        "outputs": [{ "name": "audio", "from": "vca", "from_port": "audio" }],
        "controls": controls
    })
}

#[test]
fn a_pad_playing_voices_builds_divisi_a_mixer_and_each_voice() {
    let pad = pad_voice();
    // Without the key, an instance is the one voice: itself and its six
    // modules, exposing its eight entries.
    assert_eq!(
        built(&pad, Value::Null),
        Counted {
            definitions: 1,
            instances: 7,
            exposed: 8
        }
    );
    for voices in [1, 8, 16] {
        // The instance, divisi, the mixer, and per voice its own instance
        // and six modules. Frequency and gate once, audio once; per voice
        // pedal and the four controls, and the voice's own eight entries.
        let expected = Counted {
            definitions: 1 + voices,
            instances: 3 + voices * 7,
            exposed: 2 + 1 + voices * (1 + 4) + voices * 8,
        };
        assert_eq!(
            built(&pad, json!({ "voice_count": voices })),
            expected,
            "{voices}"
        );
    }
    // The screen's own literals: a sixteen-voice pad is 115 instances
    // exposing 211 entries.
    assert_eq!((3 + 16 * 7, 2 + 1 + 16 * 5 + 16 * 8), (115, 211));
}

#[test]
fn a_voice_exposing_many_controls_exposes_them_once_per_voice_and_again_per_instance() {
    let wide = wide_voice();
    let expected = |voices: usize| Counted {
        definitions: 1 + voices,
        // The instance, divisi, the mixer, and per voice its own instance
        // and six modules.
        instances: 3 + voices * 7,
        // Frequency, gate and audio once; per voice the 300 controls
        // through the instance, and the voice's own 303.
        exposed: 3 + voices * 300 + voices * 303,
    };
    for voices in [1, 8, 16] {
        assert_eq!(
            built(&wide, json!({ "voice_count": voices })),
            expected(voices),
            "{voices}"
        );
    }
    // The count grows by 603 a voice (built above at 1, 8 and 16), which
    // puts the screen's 4,096 exposed entries between six voices and
    // seven: the literals its acceptance test holds.
    assert_eq!(
        [6, 7, 16].map(|voices| expected(voices).exposed),
        [3_621, 4_224, 9_651]
    );
}
