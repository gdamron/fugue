//! What a development's exposed controls replace, found once per type.

use serde_json::json;

use super::replacing::{config_keys, DERIVED};
use super::*;
use crate::module_config::ConfigKind;

/// A document playing `voices` voices of a development exposing `width`
/// names, every one reaching one oscillator's frequency.
fn wide(width: usize, voices: usize) -> Invention {
    let controls: Vec<_> = (0..width)
        .map(|n| json!({ "name": format!("f{n}"), "module": "osc", "control": "frequency" }))
        .collect();
    serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{ "name": "wide", "definition": {
            "version": "1.0.0",
            "modules": [{ "id": "osc", "type": "oscillator" }],
            "connections": [],
            "inputs": [{ "name": "frequency", "to": "osc", "to_port": "frequency" }],
            "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }],
            "controls": controls
        } }],
        "modules": [{ "id": "a", "type": "wide", "config": { "voice_count": voices } }],
        "connections": []
    }))
    .unwrap()
}

/// Finding them again for each name of the voices' wrapper made a wide
/// development take seconds to build.
#[test]
fn a_development_behind_voices_finds_its_keys_once_however_many_names_it_exposes() {
    let finds = |width: usize| {
        let before = DERIVED.with(|count| count.get());
        InventionBuilder::new(48_000).build(wide(width, 2)).unwrap();
        DERIVED.with(|count| count.get()) - before
    };
    let one = finds(1);
    assert!(one > 0);
    assert_eq!(finds(40), one);
}

/// A melody's scale and weights and a mixer's levels and pans, exposed in
/// a scattered order: some names reach only what a whole value replaces,
/// one fans out past it, and one whole value is exposed under two names.
fn scattered() -> Invention {
    let control = |name: &str, module: &str, control: &str| json!({ "name": name, "module": module, "control": control });
    serde_json::from_value(json!({
        "version": "1.0.0",
        "modules": [
            { "id": "m", "type": "melody" },
            { "id": "mix", "type": "mixer", "config": { "channel_count": 3 } },
            { "id": "other", "type": "mixer", "config": { "channel_count": 2 } }
        ],
        "connections": [],
        "outputs": [{ "name": "out", "from": "mix", "from_port": "audio_left" }],
        "controls": [
            control("second", "m", "degree.1"),
            control("scale", "m", "degrees"),
            control("count", "m", "degree_count"),
            control("lead", "mix", "level.0"),
            control("lead", "mix", "level.1"),
            control("weights", "m", "note_weights"),
            control("levels", "mix", "levels"),
            control("spread", "mix", "pan.2"),
            control("spread", "other", "pan.0"),
            control("weight", "m", "note_weight.3"),
            control("pans", "mix", "pans"),
            control("tones", "m", "degrees"),
            control("bass", "mix", "level.2"),
            control("first", "m", "degree.0")
        ]
    }))
    .unwrap()
}

#[test]
fn a_name_replaces_those_reaching_only_what_its_whole_value_does() {
    let found: Vec<(&str, ConfigKind, &[&str])> =
        config_keys(&scattered(), &ModuleRegistry::default())
            .iter()
            .map(|key| (key.key, key.kind, key.replaces))
            .collect();
    // Not `spread`, which also reaches another mixer.
    let scale: &[&str] = &["second", "count", "first"];
    assert_eq!(
        found,
        [
            ("scale", ConfigKind::Json, scale),
            ("weights", ConfigKind::Json, &["weight"]),
            ("levels", ConfigKind::Json, &["lead", "bass"]),
            ("tones", ConfigKind::Json, scale),
        ]
    );
}
