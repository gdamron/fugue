//! What a build hands over, for every built-in type: controls that start at
//! known values or from the config keys of their names, a surface over the
//! module it comes with, and the handles clients look up.

use super::registry::{base_config, UNBUILDABLE};
use super::*;
use crate::control_request::{DeclKind, Writer};
use crate::factory::ModuleBuildResult;
use crate::invention::load_warnings::collected;
use crate::{ControlKind, ControlMeta, ControlValue, GraphModule, ModuleRegistry};
use std::collections::BTreeMap;

/// Controls a build takes a config key for and ignores.
const NOT_STARTED: &[(&str, &str)] = &[
    ("sample_slicer", "time_ratio"),
    ("sample_slicer", "pitch_ratio"),
];

/// Choices whose config key is ignored, with no warning, unless it is text.
const TEXT_OR_IGNORED: &[(&str, &str)] = &[("filter", "filter_type"), ("lfo", "waveform")];

/// Every built-in type a test can build, in order, but those that open a
/// file or a stream.
fn types(registry: &ModuleRegistry) -> Vec<&str> {
    let mut types: Vec<&str> = (registry.types())
        .filter(|id| *id == "dac" || !registry.is_sink(id))
        .filter(|id| !UNBUILDABLE.iter().any(|(unbuildable, _)| unbuildable == id))
        .collect();
    types.sort_unstable();
    types
}

/// `type_id`'s base config, but the slicer's in the mode that has controls
/// and the delay's with a line that holds every time it lists.
fn config_with_controls(type_id: &str) -> Value {
    let mut config = base_config(type_id);
    match type_id {
        "delay" => config["max_time"] = json!(60.0),
        "sample_slicer" => config["mode"] = json!("elastic"),
        _ => {}
    }
    config
}

fn build(registry: &ModuleRegistry, type_id: &str, config: &Value) -> ModuleBuildResult {
    let built = registry.build(type_id, 48_000, config);
    built.unwrap_or_else(|error| panic!("{type_id} {config}: {error}"))
}

/// The controls config can start: not those only the module writes, events,
/// nor payloads, whose config each type reads in a form of its own.
fn startable(built: &ModuleBuildResult) -> Vec<ControlMeta> {
    let Some(surface) = &built.control_surface else {
        return Vec::new();
    };
    let mut controls = surface.controls();
    controls.retain(|meta| {
        let declared = surface.declaration(&meta.key);
        declared.is_some_and(|control| {
            let payload = control.decl.kind == DeclKind::Payload;
            control.decl.writer != Writer::Telemetry && !meta.event && !payload
        })
    });
    controls
}

/// A value `meta` can hold and does not start at.
fn another_value(meta: &ControlMeta) -> ControlValue {
    match (&meta.kind, &meta.default) {
        (ControlKind::Number { min, max, .. }, default) => {
            let ends = [*max, *min].map(ControlValue::Number);
            ends.into_iter().find(|end| end != default).unwrap()
        }
        (ControlKind::Bool, ControlValue::Bool(on)) => ControlValue::Bool(!on),
        (
            ControlKind::String {
                options: Some(options),
            },
            ControlValue::String(default),
        ) => {
            let other = options.iter().find(|option| *option != default);
            ControlValue::String(other.unwrap().clone())
        }
        other => panic!("{}: {other:?}", meta.key),
    }
}

/// Where each control starts when config does not say, by type and key, kept
/// apart from the tables that declare it: a default that moves changes how
/// saved pieces sound.
const DEFAULTS: &str = include_str!("starting_values.json");

#[test]
fn a_control_config_leaves_out_starts_at_its_known_default() {
    type Values = BTreeMap<String, ControlValue>;
    let mut known: BTreeMap<String, Values> = serde_json::from_str(DEFAULTS).unwrap();
    let registry = ModuleRegistry::default();
    let mut misses = Vec::new();
    for type_id in types(&registry) {
        let built = build(&registry, type_id, &config_with_controls(type_id));
        let held = |key: &str| built.control_surface.as_ref().unwrap().get_control(key);
        let started: Values = (startable(&built).into_iter())
            .map(|meta| (meta.key.clone(), held(&meta.key).unwrap()))
            .collect();
        let known = known.remove(type_id).unwrap_or_default();
        if started != known {
            misses.push(format!("{type_id}: {started:?}, not {known:?}"));
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
    assert!(known.is_empty(), "no such types: {known:?}");
}

/// A value of the wrong type is refused, or set aside with a warning.
#[test]
fn a_controls_config_key_starts_it() {
    let registry = ModuleRegistry::default();
    let (mut checked, mut misses) = (0, Vec::new());
    for type_id in types(&registry) {
        let base = config_with_controls(type_id);
        for meta in startable(&build(&registry, type_id, &base)) {
            let key = meta.key.as_str();
            let mut config = base.clone();
            let mut started_at = |value: Value| {
                config[key] = value;
                let built = registry.build(type_id, 48_000, &config);
                let built = built.map_err(|error| error.to_string())?;
                built.control_surface.unwrap().get_control(key)
            };
            let written = another_value(&meta);
            let started = started_at(serde_json::to_value(&written).unwrap());
            let ignored = NOT_STARTED.contains(&(type_id, key));
            if (started.as_ref() == Ok(&written)) == ignored {
                misses.push(format!("{type_id}.{key}: {written:?} gave {started:?}"));
            }

            let (started, warnings) = collected(|| started_at(json!([])));
            let named = |message: &str| message.contains(&format!("'{key}'"));
            let told = match &started {
                Ok(_) => warnings.iter().any(|warning| named(&warning.message)),
                Err(refusal) => named(refusal),
            };
            let ignored = ignored || TEXT_OR_IGNORED.contains(&(type_id, key));
            if told == ignored {
                misses.push(format!("{type_id}.{key}: [] gave {started:?}"));
            }
            checked += 1;
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
    assert!(checked > 100, "{checked} checked");
}

/// The surface a build returns reads what its own module holds.
#[test]
fn a_builds_surface_and_module_share_their_controls() {
    let registry = ModuleRegistry::default();
    for type_id in types(&registry) {
        let mut built = build(&registry, type_id, &config_with_controls(type_id));
        let declares = built.module.module().declared().is_some();
        assert_eq!(built.control_surface.is_some(), declares, "{type_id}");
        for meta in startable(&built) {
            let ControlValue::Number(value) = another_value(&meta) else {
                continue;
            };
            let module = built.module.module_mut();
            module.set_control(&meta.key, value).unwrap();
            let held = module.get_control(&meta.key).map(ControlValue::Number);
            let shown = built
                .control_surface
                .as_ref()
                .unwrap()
                .get_control(&meta.key);
            assert_eq!(shown, held, "{type_id}.{}", meta.key);
        }
    }
}

#[test]
fn a_build_returns_the_handles_and_the_kind_its_type_promises() {
    let registry = ModuleRegistry::default();
    let mut handled = Vec::new();
    for type_id in types(&registry) {
        let built = build(&registry, type_id, &base_config(type_id));
        let sink = matches!(built.module, GraphModule::Sink(_));
        assert_eq!(sink, registry.is_sink(type_id), "{type_id}");
        assert_eq!(built.sink.is_some(), sink, "{type_id}");
        handled.extend(built.handles.into_iter().map(|(name, _)| (type_id, name)));
    }
    let expected = ["agent", "code", "control_scheduler"].map(|id| (id, "controls".to_string()));
    assert_eq!(handled, expected);
}
