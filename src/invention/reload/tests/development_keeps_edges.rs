//! What a reload keeping a development instance's inner modules must not
//! keep: an edit to a development nested inside it, however declared, and
//! the voices ringing out, which fade only when the voices' definition
//! changed, and once. And what it keeps with nothing unchanged: a changed
//! mixer glides.

use super::development_keeps::{largest_step, pad, peak, shrunk_then, spare, voiced};
use super::*;
use crate::ControlWriteIntent;
use serde_json::{json, Value};

/// A development declaring its own, `tone` (a sine at `frequency`), and
/// playing it beside an lfo wired to nothing.
fn tone_inside(frequency: f64) -> Value {
    json!({
        "version": "1.0.0",
        "developments": [{ "name": "tone", "definition": {
            "version": "1.0.0",
            "modules": [{ "id": "osc", "type": "oscillator",
                "config": { "waveform": "sine", "frequency": frequency } }],
            "connections": [],
            "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }]
        } }],
        "modules": [
            { "id": "tone", "type": "tone" },
            { "id": "spare", "type": "lfo", "config": { "rate": 2.0 } }
        ],
        "connections": [],
        "outputs": [{ "name": "audio", "from": "tone", "from_port": "audio" }]
    })
}

/// How many times `heard` rises through zero.
fn rises(heard: &[f32]) -> usize {
    heard
        .windows(2)
        .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
        .count()
}

#[test]
fn an_edit_to_a_development_declared_inside_reaches_it() {
    let (mut running, pump) = start_pumped(voiced(&tone_inside(220.0), json!({})));
    // A tenth of a second: 22 cycles.
    assert!((21..=23).contains(&rises(&pump.render(75))));
    let report = running
        .reload(voiced(&tone_inside(330.0), json!({})))
        .expect("reloads");
    assert_eq!(report.swapped, ["pad"]);
    pump.render(2);
    let heard = rises(&pump.render(75));
    assert!((32..=34).contains(&heard), "{heard} cycles, not 33");
}

#[test]
fn an_edit_that_respells_a_kept_module_or_describes_a_nested_one_keeps_it() {
    // Heard from the edit on, each edit also changing the spare lfo's rate.
    let edited = |edit: fn(&mut Value)| {
        let (mut running, pump) = start_pumped(voiced(&tone_inside(220.0), json!({})));
        pump.render(75);
        let mut definition = tone_inside(220.0);
        definition["modules"][1]["config"]["rate"] = json!(3.0);
        edit(&mut definition);
        let report = running
            .reload(voiced(&definition, json!({})))
            .expect("reloads");
        assert_eq!(report.swapped, ["pad"]);
        pump.render(75)
    };
    let kept = edited(|_| {});
    let described = edited(|definition| {
        definition["developments"][0]["definition"]["description"] = json!("A plain tone.");
    });
    assert_eq!(kept, described);
    let respelled = edited(|definition| {
        let tone = &mut definition["developments"][0]["definition"];
        tone["modules"][0]["config"]["frequency"] = json!(220);
    });
    assert_eq!(kept, respelled);
    let changed = edited(|definition| {
        let tone = &mut definition["developments"][0]["definition"];
        tone["modules"][0]["config"]["frequency"] = json!(221);
    });
    assert_ne!(kept, changed);
}

/// A sine into a development holding only a mixer at `master`.
fn through_a_mixer(master: f64) -> Invention {
    let mixer = json!({
        "version": "1.0.0",
        "modules": [{ "id": "out", "type": "mixer",
            "config": { "channel_count": 1, "levels": [1.0], "master": master } }],
        "connections": [],
        "inputs": [{ "name": "audio", "to": "out", "to_port": "audio.0" }],
        "outputs": [{ "name": "audio", "from": "out", "from_port": "audio_left" }]
    });
    serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{ "name": "level", "definition": mixer }],
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 220.0 } },
            { "id": "pad", "type": "level" },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "pad", "to_port": "audio" },
            { "from": "pad", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    }))
    .unwrap()
}

#[test]
fn a_lone_changed_mixer_glides_to_its_new_level() {
    let (mut running, pump) = start_pumped(through_a_mixer(1.0));
    let before = pump.render(100);
    running.reload(through_a_mixer(0.5)).expect("reloads");
    let after = pump.render(40);
    // Over the cycle after the edit (218 frames), close to where it was,
    // not halved at once; then at half.
    let level = |heard: &[f32]| heard.iter().map(|x| x.abs()).sum::<f32>();
    let cycle = 218;
    let was = level(&before[before.len() - cycle..]);
    assert!(level(&after[..cycle]) > 0.8 * was, "it stepped");
    let settled = level(&after[after.len() - cycle..]);
    assert!(
        (settled / was - 0.5).abs() < 0.02,
        "settled at {}",
        settled / was
    );
}

#[test]
fn voices_ringing_out_ring_on_when_only_the_voices_config_changed() {
    let ringing = shrunk_then(&[]);
    // The voices' own config changes (to the value they hold), beside
    // `reuse_pitch`: each voice rebuilds, of the same definition.
    let config = json!({ "voice_count": 2, "reuse_pitch": true, "motion": 0.18 });
    let edited = shrunk_then(&[(pad(), config)]);
    let edit = 10 * 64;
    let apart = (edit..ringing.len())
        .map(|at| (ringing[at] - edited[at]).abs())
        .fold(0.0, f32::max);
    assert!(apart < 1.0e-6, "the voices ringing out moved by {apart}");
}

#[test]
fn three_edits_in_one_block_fade_the_voices_ringing_out_once() {
    let two = json!({ "voice_count": 2 });
    let one = json!({ "voice_count": 1 });
    let edited = shrunk_then(&[(spare(), two.clone())]);
    // A count change alone after it rings its dropped voice out as it
    // was: nothing else may change, the fades least of all.
    let shrunk = shrunk_then(&[(spare(), two), (spare(), one)]);
    let edit = 10 * 64;
    let apart = (edit..edited.len())
        .map(|at| (edited[at] - shrunk[at]).abs())
        .fold(0.0, f32::max);
    assert!(apart < 1.0e-6, "the third edit moved the output by {apart}");
}

#[test]
fn voices_that_can_never_rest_after_an_edit_fade_those_ringing_out() {
    // A mixer feeding itself: a loop, so the voices can never rest.
    let mut looped = pad();
    looped["modules"].as_array_mut().unwrap().push(json!({
        "id": "loop", "type": "mixer",
        "config": { "channel_count": 1, "levels": [0.0], "master": 0.0 }
    }));
    looped["connections"].as_array_mut().unwrap().push(json!({
        "from": "loop", "from_port": "audio_left", "to": "loop", "to_port": "audio.0"
    }));
    let ringing = shrunk_then(&[]);
    let edited = shrunk_then(&[(looped, json!({ "voice_count": 2 }))]);
    let edit = 10 * 64;
    let theirs = largest_step(&ringing, edit - 64..edit + 64);
    let step = largest_step(&edited, edit..edit + 64);
    assert!(
        step <= 1.5 * theirs + 1.0e-4,
        "a step of {step} at the edit, against {theirs}"
    );
}

/// A development whose `release` reaches two envelopes, long and short,
/// declared inside one playing it beside `spares` lfos: the short
/// envelope is heard.
fn layered(spares: usize) -> Value {
    let envelope = |release: f64| json!({ "attack": 0.001, "decay": 0.001, "sustain": 1.0, "release": release });
    let layers = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "long", "type": "adsr", "config": envelope(8.0) },
            { "id": "short", "type": "adsr", "config": envelope(0.05) }
        ],
        "connections": [],
        "inputs": [
            { "name": "gate", "to": "long", "to_port": "gate" },
            { "name": "gate", "to": "short", "to_port": "gate" }
        ],
        "outputs": [{ "name": "short", "from": "short", "from_port": "envelope" }],
        "controls": [
            { "name": "release", "module": "long", "control": "release" },
            { "name": "release", "module": "short", "control": "release" }
        ]
    });
    let mut modules = vec![json!({ "id": "layers", "type": "layers" })];
    modules.extend((0..spares).map(|n| json!({ "id": format!("spare{n}"), "type": "lfo" })));
    json!({
        "version": "1.0.0",
        "developments": [{ "name": "layers", "definition": layers }],
        "modules": modules,
        "connections": [],
        "inputs": [{ "name": "gate", "to": "layers", "to_port": "gate" }],
        "outputs": [{ "name": "audio", "from": "layers", "from_port": "short" }],
        "controls": [{ "name": "release", "module": "layers", "control": "release" }]
    })
}

#[test]
fn a_name_reaching_two_envelopes_returns_each_to_its_own_value() {
    let (mut running, pump) = start_pumped(voiced(&layered(1), json!({})));
    running.set_module_input("pad", "gate", 1.0).unwrap();
    pump.render(20);
    running
        .snapshot()
        .set_control_with_intent("pad", "release", 1.0.into(), ControlWriteIntent::Perform)
        .unwrap();
    pump.render(20);
    running
        .reload(voiced(&layered(2), json!({})))
        .expect("reloads");
    pump.render(2);
    // The short envelope's own 50 ms release, not the long one's.
    running.set_module_input("pad", "gate", 0.0).unwrap();
    let released = pump.render(150);
    assert!(
        peak(&released[released.len() - 64..]) < 0.01,
        "the short envelope still sounds"
    );
}
