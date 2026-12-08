//! A module whose choice picks a whole new sound path keeps the audio
//! thread clean on every option, as every module type does on its default
//! (see `catalog`): each option is published beside a dac, wired, written
//! through every control, ramped by a scheduler and contended.

use super::catalog::{exercise_in, DAC_ONLY};
use super::*;
use crate::ControlKind;

/// Choices whose options each run code no other option runs: (type,
/// control).
const PATHS: &[(&str, &str)] = &[
    ("macro_oscillator", "model"),
    ("resonator", "model"),
    ("drive", "shape"),
];

/// The options `control` of `type_id` offers, read from the built module.
fn options(registry: &ModuleRegistry, type_id: &str, control: &str) -> Vec<String> {
    let built = registry
        .probe(type_id, SAMPLE_RATE, &serde_json::json!({}))
        .unwrap_or_else(|| panic!("'{type_id}' did not build"));
    let metas = built.control_surface.expect("a control surface").controls();
    let meta = metas.iter().find(|meta| meta.key == control);
    match meta.map(|meta| &meta.kind) {
        Some(ControlKind::String {
            options: Some(options),
        }) => options.clone(),
        _ => panic!("'{type_id}' has no choice '{control}'"),
    }
}

#[test]
fn every_sound_path_keeps_the_audio_thread_clean() {
    let registry = ModuleRegistry::default();
    let mut failures = Vec::new();
    for (type_id, control) in PATHS {
        let options = options(&registry, type_id, control);
        assert!(options.len() > 1, "'{type_id}' {control}: {options:?}");
        for option in options {
            let config = serde_json::json!({ *control: option });
            match exercise_in(Rig::new(DAC_ONLY), type_id, &config) {
                Ok(reached) if reached.allocated => {
                    failures.push(format!("'{type_id}' {config}: allocated"));
                }
                Ok(_) => {}
                Err(why) => failures.push(format!("'{type_id}' {config}: {why}")),
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
