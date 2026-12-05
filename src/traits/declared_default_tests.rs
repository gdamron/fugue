//! A control lists its declared default apart from the value it holds,
//! only where the two differ, so a control at its declared default
//! serializes as it always did.

use serde_json::json;

use super::*;
use crate::ModuleRegistry;

/// An ADSR's controls, built with `config`.
fn adsr(config: serde_json::Value) -> Vec<ControlMeta> {
    let built = ModuleRegistry::default()
        .probe("adsr", 48_000, &config)
        .unwrap();
    built.control_surface.unwrap().controls()
}

fn find<'a>(metas: &'a [ControlMeta], key: &str) -> &'a ControlMeta {
    metas.iter().find(|meta| meta.key == key).unwrap()
}

#[test]
fn a_control_moved_off_its_declared_default_gives_it_apart() {
    let metas = adsr(json!({ "attack": 0.5 }));
    let attack = find(&metas, "attack");
    assert_eq!(attack.default, ControlValue::Number(0.5), "what it holds");
    assert_eq!(attack.declared_default, Some(ControlValue::Number(0.01)));
    assert_eq!(attack.declared(), &ControlValue::Number(0.01));
    let wire = serde_json::to_value(attack).unwrap();
    assert_eq!(wire["default"], json!(0.5_f32));
    assert_eq!(wire["declared_default"], json!(0.01_f32));
}

#[test]
fn a_control_at_its_declared_default_serializes_as_before() {
    let metas = adsr(json!({ "attack": 0.5 }));
    let release = find(&metas, "release");
    assert_eq!(release.declared_default, None);
    assert_eq!(release.declared(), &release.default);
    let wire = serde_json::to_string(release).unwrap();
    assert!(!wire.contains("declared_default"), "{wire}");
    // As every listing before it wrote it.
    let before = r#"{"key":"release","description":"Release time in seconds","default":0.2,"#;
    assert!(wire.starts_with(before), "{wire}");
}

#[test]
fn a_listing_written_without_the_field_reads_its_default_as_declared() {
    let older = r#"{"key":"attack","description":"Attack","default":0.5,"kind":"Bool"}"#;
    let meta: ControlMeta = serde_json::from_str(older).unwrap();
    assert_eq!(meta.declared_default, None);
    assert_eq!(meta.declared(), &ControlValue::Number(0.5));
    let back = serde_json::to_string(&meta).unwrap();
    assert_eq!(back, older);
}

#[test]
fn a_hand_built_control_declares_its_default() {
    let meta = ControlMeta::number("gain", "Gain").with_default(0.25);
    assert_eq!(meta.declared_default, None);
    assert_eq!(meta.declared(), &ControlValue::Number(0.25));
}
