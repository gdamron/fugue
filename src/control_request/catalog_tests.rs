//! Every built-in module type with controls declares them: each write is
//! a request the audio thread applies.

use super::declare::integer_domain;
use super::{apply_declared, ControlIndex, DeclKind, RtValue, Writer};
use crate::factory::ModuleBuildResult;
use crate::module_config::tests::registry::{base_config, UNBUILDABLE};
use crate::{ControlValue, Module};

/// Every built-in type but the sinks that a test can build, each built from
/// the registry harness's config with `keys` (type, key, value) set in it.
fn built_modules(keys: &[(&str, &str, serde_json::Value)]) -> Vec<(String, ModuleBuildResult)> {
    let registry = crate::ModuleRegistry::default();
    let unbuildable = |type_id: &str| UNBUILDABLE.iter().any(|(id, _)| *id == type_id);
    let buildable = |type_id: &&str| !registry.is_sink(type_id) && !unbuildable(type_id);
    let build = |type_id: &str| {
        let mut config = base_config(type_id);
        for (_, key, value) in keys.iter().filter(|(id, ..)| *id == type_id) {
            config[*key] = value.clone();
        }
        let built = registry.build(type_id, 48_000, &config);
        let built = built.unwrap_or_else(|error| panic!("'{type_id}' did not build: {error}"));
        (type_id.to_string(), built)
    };
    registry.types().filter(buildable).map(build).collect()
}

/// The config that gives the slicer its controls: only elastic mode has any.
fn elastic_slicer() -> (&'static str, &'static str, serde_json::Value) {
    ("sample_slicer", "mode", serde_json::json!("elastic"))
}

/// Every built-in type with controls declares them.
#[test]
fn every_module_type_with_controls_declares_them() {
    let mut checked = Vec::new();
    for (type_id, result) in built_modules(&[elastic_slicer()]) {
        if result.control_surface.is_none() {
            continue;
        }
        let declared = result.module.module().declared().is_some();
        assert!(declared, "'{type_id}' does not declare its controls");
        checked.push(type_id);
    }
    for expected in ["oscillator", "vca", "sample_instrument", "mixer"] {
        assert!(
            checked.iter().any(|type_id| type_id == expected),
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
    let mut checked = 0;
    for (type_id, built) in built_modules(&[]) {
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
    let (mut checked, mut misses) = (0, Vec::new());
    // The longest line: a shorter one narrows the times a delay takes.
    let long_delay = ("delay", "max_time", serde_json::json!(60.0));
    for (type_id, mut built) in built_modules(&[long_delay]) {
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

/// What `module` answers for a key nobody declares, read and written.
fn unknown_key_answers(module: &mut dyn Module) -> [Result<f32, String>; 2] {
    let key = "no_such_control";
    let read = module.get_control(key);
    [read, module.set_control(key, 0.5).map(|()| 0.5)]
}

/// A module's own number API is its declarations: it lists every declared
/// control but the payloads, reads what each holds, takes back a value it
/// holds, refuses one only the module writes, and knows no other key, a
/// payload's included.
#[test]
fn a_modules_number_api_answers_from_what_it_declares() {
    let (mut checked, mut payloads) = (0, 0);
    for (type_id, mut built) in built_modules(&[elastic_slicer()]) {
        // A scheduler lists its schedule too, as text.
        if type_id == "control_scheduler" {
            continue;
        }
        let module = built.module.module_mut();
        let Some((table, cells)) = module.declared() else {
            continue;
        };
        let table = table.clone();
        let mut metas = table.metas(|index| table.value(index, cells.load(index)?));
        metas.retain(|meta| {
            let (decl, _) = table.decl(table.resolve(&meta.key).unwrap()).unwrap();
            decl.kind != DeclKind::Payload
        });
        assert_eq!(module.controls(), metas, "'{type_id}'");

        for meta in &metas {
            let name = format!("'{type_id}.{}'", meta.key);
            let index = table.resolve(&meta.key).unwrap();
            let (decl, _) = table.decl(index).unwrap();
            let (_, cells) = module.declared().unwrap();
            let held = match cells.load(index).unwrap() {
                RtValue::F32(value) => value,
                RtValue::I32(value) => value as f32,
                RtValue::U32(value) => value as f32,
                RtValue::Bool(value) => f32::from(u8::from(value)),
            };
            assert_eq!(module.get_control(&meta.key), Ok(held), "{name}");
            if decl.event {
                continue;
            }
            let written = module.set_control(&meta.key, held);
            assert_eq!(written.is_err(), meta.read_only, "{name}: {written:?}");
            assert_eq!(module.get_control(&meta.key), Ok(held), "{name}");
            checked += 1;
        }
        for index in (0..table.len() as u16).map(ControlIndex) {
            let (decl, _) = table.decl(index).unwrap();
            if decl.kind != DeclKind::Payload {
                continue;
            }
            let key = table.key(index).unwrap();
            let refusal = format!("Unknown control: {key}");
            assert_eq!(module.get_control(&key), Err(refusal), "'{type_id}'");
            payloads += 1;
        }
        let unknown = Err("Unknown control: no_such_control".to_string());
        assert_eq!(
            unknown_key_answers(module),
            [unknown.clone(), unknown],
            "'{type_id}'"
        );
    }
    assert!(checked > 100, "{checked} checked");
    assert!(payloads > 0, "no payload was checked");
}

/// A module that declares nothing lists nothing and says it has no
/// controls; a slicer that is not elastic says why it lacks its own.
#[test]
fn a_module_that_declares_nothing_has_no_number_api() {
    let mut checked = Vec::new();
    for (type_id, mut built) in built_modules(&[]) {
        let module = built.module.module_mut();
        if module.declared().is_some() {
            continue;
        }
        assert_eq!(module.controls(), [], "'{type_id}'");
        let refusal = if type_id == "sample_slicer" {
            let why =
                "sample_slicer has no 'time_ratio' control unless built with mode \"elastic\"";
            assert_eq!(module.get_control("time_ratio"), Err(why.to_string()));
            assert_eq!(module.set_control("time_ratio", 1.0), Err(why.to_string()));
            "Unknown control: no_such_control"
        } else {
            "Module has no controls"
        };
        let refused = Err(refusal.to_string());
        assert_eq!(
            unknown_key_answers(module),
            [refused.clone(), refused],
            "'{type_id}'"
        );
        checked.push(type_id);
    }
    checked.sort_unstable();
    assert_eq!(checked, ["curve", "divisi", "sample_slicer", "sustain"]);
}
