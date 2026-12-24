//! Where a development's definition starts the exposed controls whose
//! start is not simply their first alias's: a ranged control its
//! definition starts outside its range, and a mapped one (see `entries`),
//! whose value no inner control holds.
//!
//! Found once per development type, by building the definition on a
//! control thread, and shared by the factories rebuilt from it.

use std::borrow::Cow;
use std::collections::HashSet;

use serde_json::Value;

use super::entries::{entry_map, Entries};
use super::ranges::Ranges;
use super::{DevelopmentFactory, InventionBuilder};
use crate::invention::load_warnings;

/// What [`definition_starts`] finds (see the module docs).
#[derive(Default)]
pub(crate) struct DefinitionStarts {
    /// Each unmapped control declaring a range its definition starts an
    /// alias of outside: its first alias's start, held within the range.
    held: Vec<(String, f32)>,
    /// Each mapped control's start (see [`MappedStart`]).
    pub(super) mapped: Vec<MappedStart>,
}

/// Where a mapped control starts: `start`, the value its first entry's map
/// puts that entry's target's start at, held within its range. Its mapped
/// entries start at that value mapped (see `starting_values`). Its
/// unmapped entries keep their own starts unless the definition starts one
/// outside the range (`unmapped_outside`): they then all start at `start`,
/// as every entry of an unmapped ranged control starts at its first's
/// start, held, when one starts outside.
pub(super) struct MappedStart {
    pub(super) name: String,
    pub(super) start: f32,
    pub(super) unmapped_outside: bool,
}

/// An instance's `config` with a starting value for each unmapped control
/// that declares a range its definition starts any of its aliases outside,
/// and that config leaves out: the first alias's start, held within the
/// range, as a configured value is (written to every alias, as a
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
    let Some(starts) = definition_starts(factory, sample_rate) else {
        return Cow::Borrowed(config);
    };
    let mut missing = (starts.held.iter())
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

/// What `factory`'s definition starts apart from its first aliases (see
/// [`DefinitionStarts`]). Found once, but never from a build that failed: a
/// later one may not. `None` when the definition does not build; its build
/// then reports why.
pub(super) fn definition_starts(
    factory: &DevelopmentFactory,
    sample_rate: u32,
) -> Option<&DefinitionStarts> {
    match factory.held_starts.get() {
        Some(starts) => Some(starts),
        None => {
            let found = find(factory, sample_rate)?;
            Some(factory.held_starts.get_or_init(|| found))
        }
    }
}

/// Builds the definition only when it declares a range (every mapped
/// control declares one).
fn find(factory: &DevelopmentFactory, sample_rate: u32) -> Option<DefinitionStarts> {
    let definition = &factory.definition;
    let declared = Ranges::of(&factory.name, definition);
    let named = Entries::of(&factory.name, definition);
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
        return Some(DefinitionStarts::default());
    }
    let builder = InventionBuilder::with_registry_and_registered(
        sample_rate,
        factory.registry.clone(),
        factory.registered.clone(),
        factory.loaded.clone(),
    );
    // The instance's own build reports what this one sets aside.
    let (built, _) = load_warnings::collected(|| builder.build(definition.clone()));
    let (runtime, _handles) = built.ok()?;
    let surfaces = runtime.control_surfaces.lock().unwrap().clone();
    let mut found = DefinitionStarts::default();
    for (name, (min, max)) in ranged {
        let entries = (definition.controls.iter()).filter(|control| control.name == name);
        let starts: Vec<(f32, _)> = entries
            .filter_map(|control| {
                let start = surfaces.get(&control.module)?.get_control(&control.control);
                Some((start.ok()?.as_number().ok()?, control))
            })
            .collect();
        if named.mapped(name) {
            let Some(&(start, first)) = starts.first() else {
                continue;
            };
            let map = entry_map(&factory.name, first, Some((min, max))).ok()?;
            let start = map.map_or(start, |map| map.inverse(start));
            let unmapped_outside = (starts.iter()).any(|(start, control)| {
                control.target_range.is_none() && !(min..=max).contains(start)
            });
            found.mapped.push(MappedStart {
                name: name.to_string(),
                start: start.max(min).min(max),
                unmapped_outside,
            });
            continue;
        }
        let outside = (starts.iter()).any(|(start, _)| !(min..=max).contains(start));
        if let (true, Some((first, _))) = (outside, starts.first()) {
            found.held.push((name.to_string(), first.max(min).min(max)));
        }
    }
    Some(found)
}
