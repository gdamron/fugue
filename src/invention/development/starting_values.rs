//! A development instance's starting values, built into its inner modules.
//!
//! An instance's config sets its exposed controls. Written as controls
//! after the build, a value an inner module glides to (a vca's level, a
//! gain's decibels) would glide there from the module's default as the
//! first block plays, rather than start there. So each value is first
//! recorded into the config of the inner modules its control reaches, as
//! an authored control write records it (see
//! [`authored_document::write_control`]), since a document rebuilds to the
//! sound such a write made: the modules are built at their starting values,
//! and the writes after the build find them already there.
//!
//! An inner module reads a folded value as it reads its own config, which
//! for a declared control is the live write's own coercion. When one
//! refuses a value as config, every value is asked of the modules it
//! reaches as a live write to them would be (each built on its own, at the
//! definition's config): a value one of them refuses is left out, and the
//! rest start in place, as each coerced it. The writes after the build
//! then report the one left out (see `apply_development_config`). A value
//! read only as its module is built cannot be left out: its build's
//! refusal refuses the instance.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::definition_starts::{definition_starts, MappedStart};
use super::entries::{entry_map, Entries};
use super::listing::Started;
use super::probe::{declared_starts, event_names, read_at_build};
use super::ranges::{self, Ranges};
use super::{DevelopmentFactory, DevelopmentModule, InventionBuilder};
use crate::invention::authored_document;
use crate::invention::load_warnings::{self, Warning};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::invention::DevelopmentControl;
use crate::module_config::ConfigKind;
use crate::traits::exact_number::json_scalar;
use crate::{ControlKind, ControlValue, Invention};

/// What a value folds as into one alias's module (`module`, `control`):
/// the value to write, or `None` when that module refuses it.
type Fold<'a> = &'a dyn Fn(&str, &str, ControlValue) -> Option<ControlValue>;

/// Builds `factory`'s development with its inner modules at the starting
/// values in `config`, returning what the kept build reported and the keys
/// of `config` it started its inner modules at. The first of these builds
/// to succeed is kept:
///
/// 1. every value as given, but the events (keys an alias fires): an event
///    is no value to start at, and an inner module may read its key as
///    config (a sample player's `play` as its start state) or fire it as it
///    builds (see `probe`);
/// 2. where the first build shows events its modules could not name
///    beforehand, the same without them; where a module refused a value,
///    the values each module accepts as a live write (see the module docs);
/// 3. the definition as written, when it still refuses the values, or no
///    longer has every exposed control (a count written below a position
///    another key reaches): the writes after the build then apply, or
///    report what is wrong.
pub(super) fn build_started(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    config: &Value,
) -> Result<(Built, Vec<String>), Box<dyn Error>> {
    let build = |starting| assemble(factory, sample_rate, starting);
    let start =
        |skip: &[&str], fold: Fold| with_starting_values(factory, sample_rate, config, skip, fold);
    let as_given: Fold = &|_, _, value| Some(value);
    let as_written = || build(Starting::as_written(factory.definition.clone()));

    let events = events_named(factory, sample_rate, config);
    let skip = events.as_deref().unwrap_or_default();
    let Some(given) = start(skip, as_given) else {
        return as_written();
    };
    // A value read only as its module is built (a sample instrument's
    // `groups`) cannot start elsewhere: the build it asked for refusing it
    // refuses the instance, before any other build loads what it would not.
    let must_start =
        (given.folded.iter()).any(|key| read_at_build(factory, sample_rate).contains(key));
    let second = match build(given) {
        Ok(kept) => {
            let fired = match events {
                Some(_) => Vec::new(),
                None => events_built(&kept.0, config),
            };
            if fired.is_empty() {
                return Ok(kept);
            }
            start(&fired, as_given)
        }
        Err(error) if must_start => return Err(error),
        Err(_) => {
            let accepted = accepted_by_reached(factory, sample_rate, config);
            // Values folding to what was just refused would be refused again.
            let refused = start(skip, as_given);
            start(skip, &accepted)
                .filter(|taken| !refused.is_some_and(|refused| refused.starts_alike(taken)))
        }
    };
    if let Some(Ok(kept)) = second.map(build) {
        return Ok(kept);
    }
    as_written()
}

/// The keys of an instance's config.
fn keys(config: &Value) -> impl Iterator<Item = &str> {
    (config.as_object().into_iter().flatten()).map(|(key, _)| key.as_str())
}

/// The keys of `config` that fire an event, or `None` when the modules of
/// `factory`'s development cannot name their events before it is built.
/// Asked of them only for an instance configuring something.
fn events_named<'a>(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    config: &'a Value,
) -> Option<Vec<&'a str>> {
    if keys(config).next().is_none() {
        return Some(Vec::new());
    }
    let events = event_names(factory, sample_rate).as_ref()?;
    Some(keys(config).filter(|key| events.contains(*key)).collect())
}

/// The keys of `config` that fire an event on the surface `built`.
fn events_built<'a>((_, surface, _): &Built, config: &'a Value) -> Vec<&'a str> {
    keys(config)
        .filter(|key| (surface.declaration(key)).is_some_and(|found| found.decl.event))
        .collect()
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has built a development's definition.
    pub(super) static ASSEMBLED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Each definition this thread has built: how many modules it holds
    /// and how many entries (inputs, outputs and controls) it exposes.
    pub(super) static ASSEMBLED_SIZES: std::cell::RefCell<Vec<(usize, usize)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A development built, with its surface and what its build reported (see
/// [`load_warnings`]).
pub(super) type Built = (DevelopmentModule, ControlSurfaceInstance, Vec<Warning>);

/// A definition with an instance's starting values folded in (see
/// [`with_starting_values`]).
struct Starting {
    definition: Invention,
    /// The keys of the instance's config folded in (whose declared
    /// defaults its definition then says, see `probe`).
    folded: Vec<String>,
    /// The value each mapped control starts at, where its mapped entries
    /// were started at it (see `entries`).
    exposed: Vec<(String, f32)>,
}

impl Starting {
    fn as_written(definition: Invention) -> Self {
        Self {
            definition,
            folded: Vec::new(),
            exposed: Vec::new(),
        }
    }

    /// Whether its modules are configured as `other`'s are.
    fn starts_alike(&self, other: &Self) -> bool {
        let modules = self.definition.modules.iter();
        (modules.zip(&other.definition.modules)).all(|(a, b)| a.config == b.config)
    }
}

/// `factory`'s development built from `starting`'s definition, one of its
/// own, with the keys folded into it.
fn assemble(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    starting: Starting,
) -> Result<(Built, Vec<String>), Box<dyn Error>> {
    let Starting {
        definition,
        folded,
        exposed,
    } = starting;
    let builder = InventionBuilder::with_registry_and_registered(
        sample_rate,
        factory.registry.clone(),
        factory.registered.clone(),
        factory.loaded.clone(),
    );
    #[cfg(test)]
    {
        ASSEMBLED.with(|count| count.set(count.get() + 1));
        let exposed =
            definition.inputs.len() + definition.outputs.len() + definition.controls.len();
        ASSEMBLED_SIZES.with(|sizes| sizes.borrow_mut().push((definition.modules.len(), exposed)));
    }
    // Collected so the inner build keeps its warnings for this instance to
    // report, naming itself, rather than printing them first.
    let (built, _) = load_warnings::collected(|| builder.build(definition));
    let (runtime, _handles) = built?;
    let warnings = std::mem::take(&mut runtime.state.lock().unwrap().load_warnings);
    let started = Started {
        folded: &folded,
        starts: (!folded.is_empty()).then(|| declared_starts(factory, sample_rate)),
        exposed: &exposed,
    };
    let (module, surface) =
        DevelopmentModule::started(&factory.name, runtime, &factory.definition, &started)?;
    Ok(((module, surface, warnings), folded))
}

/// What each value of `config` folds as into each inner module it reaches,
/// asked of that module as a live write to it would be: built on its own at
/// the definition's config, it coerces the value and takes it as a write,
/// or refuses it. An event folds as nothing, as no value to start at. A
/// module that cannot be built on its own takes each value as given; its
/// build then reports what is wrong.
fn accepted_by_reached(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    config: &Value,
) -> impl Fn(&str, &str, ControlValue) -> Option<ControlValue> {
    let definition = &factory.definition;
    let configured = config.as_object();
    let reached: HashSet<&str> = (definition.controls.iter())
        .filter(|alias| configured.is_some_and(|map| map.contains_key(&alias.name)))
        .map(|alias| alias.module.as_str())
        .collect();
    // Built to validate, as a document is before it loads: nothing plays,
    // records or reports, and the developments it declares are registered.
    let registered = factory.registered.lock().unwrap().clone();
    let registry = InventionBuilder::with_registry_and_registered(
        sample_rate,
        factory.registry.for_validation(),
        Arc::new(Mutex::new(registered)),
        factory.loaded.clone(),
    )
    .register_developments_only(definition);
    let mut surfaces: HashMap<String, ControlSurfaceInstance> = HashMap::new();
    if let Ok(registry) = registry {
        for spec in (definition.modules.iter()).filter(|spec| reached.contains(spec.id.as_str())) {
            let (built, _) = load_warnings::collected(|| {
                registry.build(&spec.module_type, sample_rate, &spec.config)
            });
            if let Some(surface) = built.ok().and_then(|built| built.control_surface) {
                surfaces.insert(spec.id.clone(), surface);
            }
        }
    }
    move |module: &str, control: &str, value: ControlValue| {
        let Some(surface) = surfaces.get(module) else {
            return Some(value);
        };
        if (surface.declaration(control)).is_some_and(|found| found.decl.event) {
            return None;
        }
        let value = surface.coerce_value(control, value);
        let (taken, _) = load_warnings::collected(|| surface.set_control(control, value.clone()));
        taken.ok().map(|()| value)
    }
}

/// `factory`'s definition with each scalar value of an instance's `config`,
/// but those of the keys in `skip`, written into the config of every inner
/// module its control reaches, under that control's key, as `fold` has
/// that module take it (mapped first for an entry with a `target_range`),
/// with the keys written that no other key of `config` shares a target
/// with (a shared target holds whichever is written last, which the writes
/// after the build decide). A mapped control `config` leaves out starts
/// its mapped entries where its definition starts it (see
/// `definition_starts`). `None` when no value reaches a module. A value one
/// of its modules refuses is written to none of them, as a live write to
/// its control changes none of them.
fn with_starting_values(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    config: &Value,
    skip: &[&str],
    fold: Fold,
) -> Option<Starting> {
    let empty = serde_json::Map::new();
    let values = config.as_object().unwrap_or(&empty);
    let named = Entries::of(&factory.name, &factory.definition);
    let folding = Folding {
        factory,
        ranges: Ranges::of(&factory.name, &factory.definition),
        values,
        fold,
    };
    let mut starting = Starting::as_written(factory.definition.clone());
    for (name, value) in values {
        if skip.contains(&name.as_str()) {
            continue;
        }
        let Some(value) = json_scalar(value) else {
            continue;
        };
        // Held within the range its control declares, as a write to it is.
        let value = ranges::held(value, folding.range(name));
        let entries = folding.entries(name);
        if !matches!(folding.write(&mut starting, entries, &value), Some(1..)) {
            continue;
        }
        starting.folded.push(name.clone());
        if let (true, Ok(number)) = (named.mapped(name), value.as_number()) {
            starting.exposed.push((name.clone(), number));
        }
    }
    // A mapped control left out starts its mapped entries where its
    // definition starts it, and its unmapped entries too where one starts
    // outside its range (see `MappedStart`); the rest start as their
    // definition does. An entry whose inner control a configured key also
    // reaches starts where that key puts it.
    let starts = (definition_starts(factory, sample_rate).into_iter())
        .flat_map(|starts| starts.mapped.iter())
        .filter(|mapped| !values.contains_key(&mapped.name));
    for MappedStart {
        name,
        start,
        unmapped_outside,
    } in starts
    {
        let entries = (folding.entries(name))
            .filter(|alias| alias.target_range.is_some() || *unmapped_outside)
            .filter(|alias| !folding.shared(alias));
        let value = ControlValue::Number(*start);
        if (folding.write(&mut starting, entries, &value)).is_some() {
            starting.exposed.push((name.clone(), *start));
        }
    }
    if starting.folded.is_empty() && starting.exposed.is_empty() {
        return None;
    }
    (starting.folded).retain(|name| !folding.entries(name).any(|alias| folding.shared(alias)));
    Some(starting)
}

/// What an instance's starting values are folded into its definition with.
struct Folding<'a> {
    factory: &'a DevelopmentFactory,
    ranges: Ranges<'a>,
    /// The instance's config.
    values: &'a serde_json::Map<String, Value>,
    fold: Fold<'a>,
}

impl<'a> Folding<'a> {
    /// The entries of exposed control `name`, in the definition's order.
    fn entries<'n>(
        &self,
        name: &'n str,
    ) -> impl Iterator<Item = &'a DevelopmentControl> + use<'a, 'n> {
        let controls = &self.factory.definition.controls;
        controls.iter().filter(move |alias| alias.name == name)
    }

    /// The range `name` declares; one the build refuses is reported by the
    /// build.
    fn range(&self, name: &str) -> Option<(f32, f32)> {
        self.ranges.get(name).ok().flatten()
    }

    /// Whether a configured key other than `alias`'s own reaches its inner
    /// control too.
    fn shared(&self, alias: &DevelopmentControl) -> bool {
        (self.factory.definition.controls.iter())
            .filter(|other| other.module == alias.module && other.control == alias.control)
            .any(|other| other.name != alias.name && self.values.contains_key(&other.name))
    }

    /// Folds `value`, a value of the control `entries` expose, into
    /// `starting` for each of them, mapped when the entry maps the control:
    /// how many, or `None`, with nothing written, when a module refuses its
    /// own.
    fn write(
        &self,
        starting: &mut Starting,
        entries: impl Iterator<Item = &'a DevelopmentControl>,
        value: &ControlValue,
    ) -> Option<usize> {
        let folds: Vec<_> = entries
            .map(|alias| {
                let value = self.handed(alias, value);
                Some((alias, (self.fold)(&alias.module, &alias.control, value)?))
            })
            .collect::<Option<_>>()?;
        let count = folds.len();
        for (alias, value) in folds {
            let value = match self.is_switch(alias) {
                true => value.coerced_to(&ControlKind::Bool),
                false => value,
            };
            let (module, control) = (&alias.module, &alias.control);
            let keys_of = |module_type: &str| self.factory.registry.config_keys(module_type);
            let definition = &mut starting.definition;
            authored_document::write_control(definition, module, control, &value, keys_of);
        }
        Some(count)
    }

    /// `value` of its control as entry `alias` is handed it.
    fn handed(&self, alias: &DevelopmentControl, value: &ControlValue) -> ControlValue {
        let map = entry_map(&self.factory.name, alias, self.range(&alias.name));
        match (value, map) {
            (ControlValue::Number(number), Ok(Some(map))) => {
                ControlValue::Number(map.forward(*number))
            }
            _ => value.clone(),
        }
    }

    /// Whether `alias` reaches a config key that is a switch: a control
    /// reads one written as text, a config key does not.
    fn is_switch(&self, alias: &DevelopmentControl) -> bool {
        let modules = &self.factory.definition.modules;
        let reached = modules.iter().find(|spec| spec.id == alias.module);
        reached.is_some_and(|spec| {
            (self.factory.registry.config_keys(&spec.module_type).iter())
                .any(|key| key.key == alias.control && key.kind == ConfigKind::Bool)
        })
    }
}
