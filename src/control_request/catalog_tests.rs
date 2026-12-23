//! Every built-in module type with controls declares them: each write is
//! a request the audio thread applies.

use super::declare::integer_domain;
use super::{apply_declared, ControlIndex, DeclKind, RtValue, Writer};
use crate::module_config::tests::registry::{base_config, UNBUILDABLE};
use crate::ControlValue;

/// Every built-in type builds (from the registry harness's config) unless
/// it cannot be built in a test at all, and every one with controls
/// declares them.
#[test]
fn every_module_type_with_controls_declares_them() {
    let registry = crate::ModuleRegistry::default();
    let mut checked = Vec::new();
    for type_id in registry.types() {
        if registry.is_sink(type_id) || UNBUILDABLE.iter().any(|(id, _)| *id == type_id) {
            continue;
        }
        let mut config = base_config(type_id);
        if type_id == "sample_slicer" {
            // Its controls exist only in elastic mode.
            config["mode"] = serde_json::json!("elastic");
        }
        let built = registry.build(type_id, 48_000, &config);
        let result = built.unwrap_or_else(|error| panic!("'{type_id}' did not build: {error}"));
        if result.control_surface.is_none() {
            continue;
        }
        let declared = result.module.module().declared().is_some();
        assert!(declared, "'{type_id}' does not declare its controls");
        checked.push(type_id);
    }
    for expected in ["oscillator", "vca", "sample_instrument", "mixer"] {
        assert!(
            checked.contains(&expected),
            "'{expected}' not checked: {checked:?}"
        );
    }
}

/// A write a surface takes outside a request (an undeclared control's,
/// on the control thread) never reaches a declared control: that is the
/// request's to apply, on the audio thread. Every built type is checked,
/// each declared control holding a number or a boolean written a
/// different value.
#[test]
fn an_undeclared_write_leaves_every_declared_control_as_it_was() {
    let registry = crate::ModuleRegistry::default();
    let mut checked = 0;
    for type_id in registry.types() {
        if registry.is_sink(type_id) || UNBUILDABLE.iter().any(|(id, _)| *id == type_id) {
            continue;
        }
        let built = registry.build(type_id, 48_000, &base_config(type_id));
        let built = built.unwrap_or_else(|error| panic!("'{type_id}' did not build: {error}"));
        let Some(surface) = built.control_surface else {
            continue;
        };
        for meta in surface.controls() {
            let key = meta.key.as_str();
            let Ok(before) = surface.get_control(key) else {
                continue;
            };
            let other = match before {
                ControlValue::Number(value) => ControlValue::Number(value + 1.0),
                ControlValue::Bool(value) => ControlValue::Bool(!value),
                _ => continue,
            };
            if !surface.declares(key) {
                continue;
            }
            let _ = surface.set_undeclared(key, other);
            let after = surface.get_control(key);
            assert_eq!(after.as_ref(), Ok(&before), "'{type_id}.{key}'");
            checked += 1;
        }
    }
    assert!(checked > 0, "no declared control was checked");
}

/// A control that declares a clamp holds its nearest limit when written past
/// it, before its module has played and while it does, and reads back so.
#[test]
fn a_control_that_declares_a_clamp_holds_its_limits() {
    let registry = crate::ModuleRegistry::default();
    let (mut checked, mut misses) = (0, Vec::new());
    for type_id in registry.types() {
        if registry.is_sink(type_id) || UNBUILDABLE.iter().any(|(id, _)| *id == type_id) {
            continue;
        }
        let mut config = base_config(type_id);
        if type_id == "delay" {
            // A shorter line narrows the times it takes.
            config["max_time"] = serde_json::json!(60.0);
        }
        let built = registry.build(type_id, 48_000, &config);
        let mut built = built.unwrap_or_else(|error| panic!("'{type_id}' did not build: {error}"));
        let module = built.module.module_mut();
        let Some((table, _)) = module.declared() else {
            continue;
        };
        let table = table.clone();
        for played in [false, true] {
            for index in (0..table.len() as u16).map(ControlIndex) {
                let (decl, _) = table.decl(index).unwrap();
                let Some((min, max)) = decl.clamp.filter(|_| decl.writer != Writer::Telemetry)
                else {
                    continue;
                };
                let past = match decl.kind {
                    DeclKind::Integer { min, max } => {
                        let (low, high) = integer_domain(min, max, decl.clamp);
                        [
                            (min.saturating_sub(1).max(low), min),
                            (max.saturating_add(1).min(high), max),
                        ]
                        .map(|(past, limit)| (RtValue::I32(past), RtValue::I32(limit)))
                    }
                    _ => [(min - 1.0, min), ((max * 2.0 + 1.0).min(f32::MAX), max)]
                        .map(|(past, limit)| (RtValue::F32(past), RtValue::F32(limit))),
                };
                if apply_declared(module, index, past[0].1).is_err() {
                    // An index past the module's size (a mixer's channels).
                    continue;
                }
                for (written, limit) in past {
                    let applied = apply_declared(module, index, written);
                    let held = module.declared().and_then(|(_, cells)| cells.load(index));
                    checked += 1;
                    if applied.is_err() || held != Some(limit) {
                        let key = table.key(index).unwrap();
                        misses.push(format!(
                            "{type_id}.{key} (played: {played}): {written:?} gave {applied:?}, {held:?}"
                        ));
                    }
                }
            }
            module.process(64);
        }
    }
    assert!(
        misses.is_empty(),
        "{checked} checked:\n{}",
        misses.join("\n")
    );
    assert!(checked > 0);
}
