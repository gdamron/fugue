//! A control value recorded into a module's config rebuilds as written,
//! across the built-in catalog.
//!
//! An authored control write records the value into the module's config
//! under the control's key (`authored_document::write_control`), so a saved
//! document must rebuild to the sound that was written, with every control
//! it had.

use super::*;
use crate::invention::shown_controls::surface_has;
use crate::ModuleRegistry;

/// Live telemetry the runtime writes through the setter, never authored
/// (agent telemetry is read-only, so its setter refuses it).
const TELEMETRY: &[&str] = &["code.last_error", "code.status"];

/// Controls whose value is checked elsewhere: an action rather than a state
/// (a kit's `play`, a note, a cell `next_cell`), or a schedule that needs a
/// runtime to resolve against (see the scheduler's own tests).
const ELSEWHERE: &[&str] = &[
    "sample_kit.play",
    "sample_instrument.note_on",
    "sample_instrument.note_off",
    "cell_sequencer.next_cell",
    "control_scheduler.schedule",
];

/// Values to try, in order, until one changes the control.
fn probes(key: &str, meta: &ControlMeta) -> Vec<ControlValue> {
    let text = |values: &[&str]| -> Vec<ControlValue> {
        values
            .iter()
            .map(|v| ControlValue::String(v.to_string()))
            .collect()
    };
    match (&meta.kind, key) {
        // A sample's asset (`asset`, a slot's `asset.N`) takes a file that
        // loads.
        (_, "asset") => vec![ControlValue::String(other_wav())],
        (_, key) if key.starts_with("asset.") => vec![ControlValue::String(other_wav())],
        (_, "pattern") => text(&[
            r#"[{"note": 64, "gate_length": 1.0}, null]"#,
            r#"[64, null, 67]"#,
        ]),
        (_, "cells") => text(&[r#"[[{"note": 64}, null]]"#, r#"[[64, null, 67]]"#]),
        (_, "degrees") => text(&["[0, 3, 7]"]),
        (_, "note_weights") => text(&["[2, 1]"]),
        (
            ControlKind::String {
                options: Some(options),
            },
            _,
        ) => text(&options.iter().map(String::as_str).collect::<Vec<_>>()),
        (ControlKind::String { options: None }, _) => text(&["a phrase", "local:other"]),
        (ControlKind::Bool, _) => vec![ControlValue::Bool(true), ControlValue::Bool(false)],
        (ControlKind::Number { .. }, _) => [0.25, 0.5, 3.0, 60.0, 2.0]
            .map(ControlValue::Number)
            .to_vec(),
    }
}

/// A loadable WAV other than the one the base configs name.
fn other_wav() -> String {
    static PATH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let name = format!("fugue-config-fidelity-{}.wav", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::copy(
            crate::module_config::tests::registry::eight_frame_wav(),
            &path,
        )
        .unwrap();
        path.to_string_lossy().into_owned()
    })
    .clone()
}

/// The config each type is built from before probing: enough that every
/// control has a value to change to (a sample slot, so the multi-sample
/// modules have per-slot controls).
fn base_config(type_id: &str) -> serde_json::Value {
    let wav = crate::module_config::tests::registry::eight_frame_wav;
    match type_id {
        // Four cells, so a probed `select_cell` names a cell in the bank (a
        // selection past it plays the bank's last cell).
        "cell_sequencer" => serde_json::json!({ "cells": [[60, null], [62], [64], [65]] }),
        "sample_kit" => serde_json::json!({ "samples": [{ "key": 36, "asset": wav() }] }),
        "sample_instrument" => {
            serde_json::json!({ "zones": [{ "root_note": 60, "asset": wav() }] })
        }
        _ => serde_json::json!({}),
    }
}

#[test]
fn every_control_rebuilds_from_the_value_recorded_in_its_config() {
    let registry = ModuleRegistry::default();
    let mut misses = Vec::new();
    let mut checked = 0;
    for type_id in registry.types() {
        if registry.is_sink(type_id) {
            continue;
        }
        let base = base_config(type_id);
        let Ok(built) = registry.build(type_id, 48_000, &base) else {
            continue;
        };
        let Some(surface) = built.control_surface else {
            continue;
        };
        let keys: Vec<String> = surface.controls().into_iter().map(|m| m.key).collect();
        for meta in surface.controls() {
            let name = format!("{type_id}.{}", meta.key);
            if TELEMETRY.contains(&name.as_str()) || ELSEWHERE.contains(&name.as_str()) {
                continue;
            }
            let key = meta.key.as_str();
            // An event fires; no config records it (a clock's `reset`).
            if surface
                .declaration(key)
                .is_some_and(|found| found.decl.event)
            {
                continue;
            }
            let Ok(before) = surface.get_control(key) else {
                continue;
            };
            // The first probe the setter accepts and that changes the value.
            let applied = probes(key, &meta).into_iter().find_map(|value| {
                let value = surface.coerce_value(key, value);
                surface.set_control(key, value).ok()?;
                let applied = surface.get_control(key).ok()?;
                (applied != before).then_some(applied)
            });
            let Some(applied) = applied else {
                // A choice of one option has nothing to change to.
                let one_option = matches!(
                    &meta.kind,
                    ControlKind::String { options: Some(options) } if options.len() < 2
                );
                // Read-only controls take no write; anything else must.
                if !one_option && surface.set_control(key, before.clone()).is_ok() {
                    misses.push(format!("{name}: no probe changed it"));
                }
                continue;
            };
            let mut document = crate::Invention::from_json(
                r#"{"version": "1.0.0", "modules": [{"id": "m", "type": "x"}], "connections": []}"#,
            )
            .unwrap();
            document.modules[0].config = base.clone();
            crate::invention::authored_document::write_control(
                &mut document,
                "m",
                key,
                &applied,
                |_| registry.config_keys(type_id),
            );
            let config = &document.modules[0].config;
            // It keeps every control it had too, so a piece listing one
            // in `shown_controls` still loads after the write.
            let rebuilt = registry
                .build(type_id, 48_000, config)
                .map_err(|error| error.to_string())
                .and_then(|built| {
                    let surface = built.control_surface.ok_or("no controls")?;
                    match keys.iter().find(|key| !surface_has(&surface, key)) {
                        Some(lost) => Err(format!("lost control {lost}")),
                        None => surface.get_control(key),
                    }
                });
            match rebuilt {
                Ok(value) if value == applied => checked += 1,
                other => misses.push(format!("{name} = {applied:?} rebuilt as {other:?}")),
            }
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
    assert!(checked > 60, "only {checked} controls checked");
}
