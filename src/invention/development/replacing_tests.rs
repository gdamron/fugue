//! What a development's exposed controls replace, found once per type:
//! a wide development behind a voiced wrapper builds in time.

use std::time::{Duration, Instant};

use serde_json::json;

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

/// Found once per type and by grouping the names, the keys of 300 names
/// behind two voices take about a quarter of a second a voice in a debug
/// build; found again for each name of the voices' wrapper, each time by
/// scanning every name against every other, they took about 20 s a voice.
/// The bound leaves room for a loaded machine.
#[test]
fn a_wide_development_behind_voices_builds_in_well_under_its_old_time() {
    let voices = 2;
    let started = Instant::now();
    InventionBuilder::new(48_000)
        .build(wide(300, voices))
        .unwrap();
    let took = started.elapsed();
    eprintln!("300 names, {voices} voices: {took:?}");
    assert!(
        took < Duration::from_secs(4 * voices as u64),
        "took {took:?} for {voices} voices"
    );
}

/// The keys as they were found before names were grouped: each control
/// scanning every other, and every other's entries again.
fn scanned(
    definition: &Invention,
    registry: &ModuleRegistry,
) -> Vec<(String, ConfigKind, Vec<String>)> {
    use crate::module_config::{names, replaced_by};
    let type_of = |module: &str| {
        let spec = definition.modules.iter().find(|spec| spec.id == module);
        spec.map(|spec| spec.module_type.as_str())
    };
    let mut derived: Vec<(String, ConfigKind, Vec<String>)> = Vec::new();
    for control in &definition.controls {
        let Some(inner) = type_of(&control.module).map(|t| registry.config_keys(t)) else {
            continue;
        };
        let Some(declared) = inner.iter().find(|key| key.key == control.control) else {
            continue;
        };
        let replaces = replaced_by(inner, &control.control);
        let within = |name: &str| {
            let mut targets = (definition.controls.iter()).filter(|other| other.name == name);
            targets.all(|other| {
                other.module == control.module
                    && replaces.iter().any(|key| names(key, &other.control))
            })
        };
        let reached: Vec<String> = (definition.controls.iter())
            .filter(|other| other.name != control.name && within(&other.name))
            .map(|other| other.name.clone())
            .collect();
        let at = match derived.iter().position(|(name, ..)| *name == control.name) {
            Some(at) => at,
            None => {
                derived.push((control.name.clone(), declared.kind, Vec::new()));
                derived.len() - 1
            }
        };
        for name in reached {
            if !derived[at].2.contains(&name) {
                derived[at].2.push(name);
            }
        }
    }
    derived.retain(|(_, _, replaces)| !replaces.is_empty());
    derived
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
fn grouping_the_names_finds_the_keys_scanning_found() {
    let registry = ModuleRegistry::default();
    for definition in [
        scattered(),
        wide(40, 1).developments[0]
            .definition
            .clone()
            .map(|d| *d)
            .unwrap(),
    ] {
        let found: Vec<(String, ConfigKind, Vec<String>)> =
            super::replacing::config_keys(&definition, &registry)
                .iter()
                .map(|key| {
                    let replaces = key.replaces.iter().map(|name| name.to_string());
                    (key.key.to_string(), key.kind, replaces.collect())
                })
                .collect();
        assert_eq!(found, scanned(&definition, &registry));
    }
    // The scattered definition replaces something under every whole value.
    let found = super::replacing::config_keys(&scattered(), &registry);
    let keys: Vec<&str> = found.iter().map(|key| key.key).collect();
    assert_eq!(keys, ["scale", "weights", "levels", "tones"]);
}
