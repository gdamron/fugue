//! Where a development's definition starts the ranged exposed controls it
//! starts outside their range: found once per development type, by building
//! the definition on a control thread, and shared by the factories rebuilt
//! from it.

use std::borrow::Cow;
use std::collections::HashSet;

use serde_json::Value;

use super::ranges::Ranges;
use super::{DevelopmentFactory, InventionBuilder};

/// An instance's `config` with a starting value for each control that
/// declares a range its definition starts any of its aliases outside, and
/// that config leaves out: the first alias's start, held within
/// the range, as a configured value is (written to every alias, as a
/// configured one is). `config` as is when there is none.
pub(super) fn with_held_starts<'a>(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    config: &'a Value,
) -> Cow<'a, Value> {
    let empty = serde_json::Map::new();
    let configured = match config {
        Value::Null => &empty,
        Value::Object(map) => map,
        _ => return Cow::Borrowed(config),
    };
    // Found once, but never from a build that failed: a later one may not.
    let held = match factory.held_starts.get() {
        Some(held) => held,
        None => match held_starts(factory, sample_rate) {
            Some(found) => factory.held_starts.get_or_init(|| found),
            None => return Cow::Borrowed(config),
        },
    };
    let mut missing = (held.iter())
        .filter(|(name, _)| !configured.contains_key(name))
        .peekable();
    if missing.peek().is_none() {
        return Cow::Borrowed(config);
    }
    let mut with_held = configured.clone();
    for (name, start) in missing {
        with_held.insert(name.clone(), Value::from(f64::from(*start)));
    }
    Cow::Owned(Value::Object(with_held))
}

/// Each control `factory`'s definition declares a range for and starts an
/// alias of outside it, with its first alias's start held within it. Builds
/// the definition only when it declares a range; a definition that fails to
/// build has nothing held (`None`), and its build reports why.
fn held_starts(factory: &DevelopmentFactory, sample_rate: u32) -> Option<Vec<(String, f32)>> {
    let definition = &factory.definition;
    let declared = Ranges::of(&factory.name, definition);
    let mut ranged: Vec<(&str, (f32, f32))> = Vec::new();
    let mut seen = HashSet::new();
    for control in &definition.controls {
        if let Ok(Some(range)) = declared.get(&control.name) {
            if seen.insert(control.name.as_str()) {
                ranged.push((&control.name, range));
            }
        }
    }
    if ranged.is_empty() {
        return Some(Vec::new());
    }
    let builder = InventionBuilder::with_registry_and_registered(
        sample_rate,
        factory.registry.clone(),
        factory.registered.clone(),
        factory.loaded.clone(),
    );
    let (runtime, _handles) = builder.build(definition.clone()).ok()?;
    let surfaces = runtime.control_surfaces.lock().unwrap().clone();
    let mut held = Vec::new();
    for (name, (min, max)) in ranged {
        let starts: Vec<f32> = (definition.controls.iter())
            .filter(|control| control.name == name)
            .filter_map(|control| {
                let start = surfaces.get(&control.module)?.get_control(&control.control);
                start.ok()?.as_number().ok()
            })
            .collect();
        let outside = starts.iter().any(|start| !(min..=max).contains(start));
        if let (true, Some(first)) = (outside, starts.first()) {
            held.push((name.to_string(), first.max(min).min(max)));
        }
    }
    Some(held)
}
