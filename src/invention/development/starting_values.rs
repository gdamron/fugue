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
//! then report the one left out (see `apply_development_config`).

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::listing::Started;
use super::probe::{declared_starts, event_names};
use super::ranges::{self, Ranges};
use super::{DevelopmentFactory, DevelopmentModule, InventionBuilder};
use crate::invention::authored_document;
use crate::invention::load_warnings::{self, Warning};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::traits::exact_number::json_scalar;
use crate::{ControlValue, Invention};

/// What a value folds as into one alias's module (`module`, `control`):
/// the value to write, or `None` when that module refuses it.
type Fold<'a> = &'a dyn Fn(&str, &str, ControlValue) -> Option<ControlValue>;

/// Builds `factory`'s development with its inner modules at the starting
/// values in `config`, assembling its definition once. An event (a key an
/// alias fires) is no value to start at, so it is never folded: an inner
/// module may read its key as config (a sample player's `play` as its
/// start state), or fire it as it builds (see `probe`); events its
/// modules cannot name beforehand are found on the built surface, in a
/// second build without them. A value an inner module refuses as config
/// is left out, as its live write would be refused, and the rest start in
/// place, in a second build (see the module docs). A definition that still
/// refuses the values, or that no longer has every exposed control (a
/// count written below a position another key reaches), builds as
/// written, a third time: the writes after the build then apply, or
/// report what is wrong, as they always did. Returns what the kept build
/// reported, and the keys of `config` the kept build started its inner
/// modules at.
pub(super) fn build_started(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    config: &Value,
) -> Result<(Built, Vec<String>), Box<dyn Error>> {
    let assemble = |definition: Invention, folded: &[String]| {
        assemble(factory, sample_rate, definition, folded)
    };
    let as_written = || assemble(factory.definition.clone(), &[]).map(|built| (built, Vec::new()));
    let keys: Vec<&str> = (config.as_object().into_iter().flatten())
        .map(|(key, _)| key.as_str())
        .collect();
    // Asked only of an instance configuring something.
    let none = HashSet::new();
    let events = match keys.is_empty() {
        true => Some(&none),
        false => event_names(factory, sample_rate).as_ref(),
    };
    let mut skip: Vec<&str> = match events {
        Some(events) => keys
            .iter()
            .copied()
            .filter(|key| events.contains(*key))
            .collect(),
        None => Vec::new(),
    };
    let as_given: Fold = &|_, _, value| Some(value);
    let Some((started, folded)) = with_starting_values(factory, config, &skip, as_given) else {
        return as_written();
    };
    if let Ok(built) = assemble(started, &folded) {
        // Events its modules could not say beforehand are found as they
        // were before: on the built surface, building again without them.
        let fired: Vec<&str> = match events {
            Some(_) => Vec::new(),
            None => (keys.iter().copied())
                .filter(|key| (built.1.declaration(key)).is_some_and(|found| found.decl.event))
                .collect(),
        };
        if fired.is_empty() {
            return Ok((built, folded));
        }
        skip = fired;
        return match with_starting_values(factory, config, &skip, as_given) {
            Some((started, folded)) => match assemble(started, &folded) {
                Ok(built) => Ok((built, folded)),
                Err(_) => as_written(),
            },
            None => as_written(),
        };
    }
    let accepted = accepted_by_reached(factory, sample_rate, config);
    let accepted: Fold = &|module, control, value| accepted(module, control, value);
    match with_starting_values(factory, config, &skip, accepted) {
        // The values each module takes, when they differ from those it
        // refused, may build where those did not.
        Some((started, folded)) if !refuses_alike(&started, factory, config, &skip) => {
            match assemble(started, &folded) {
                Ok(built) => Ok((built, folded)),
                Err(_) => as_written(),
            }
        }
        _ => as_written(),
    }
}

/// Whether `started` folds exactly what the first build folded, which its
/// definition refused: no value was left out or coerced.
fn refuses_alike(
    started: &Invention,
    factory: &DevelopmentFactory,
    config: &Value,
    skip: &[&str],
) -> bool {
    let as_given: Fold = &|_, _, value| Some(value);
    with_starting_values(factory, config, skip, as_given).is_some_and(|(given, _)| {
        (given.modules.iter().zip(&started.modules)).all(|(a, b)| a.config == b.config)
    })
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has built a development's definition.
    pub(super) static ASSEMBLED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A development built, with its surface and what its build reported (see
/// [`load_warnings`]).
pub(super) type Built = (DevelopmentModule, ControlSurfaceInstance, Vec<Warning>);

/// `factory`'s development built from `definition`, one of its own, with
/// the keys of an instance's config `folded` into it (whose declared
/// defaults its definition then says, see `probe`).
fn assemble(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    definition: Invention,
    folded: &[String],
) -> Result<Built, Box<dyn Error>> {
    let builder = InventionBuilder::with_registry_and_registered(
        sample_rate,
        factory.registry.clone(),
        factory.registered.clone(),
        factory.loaded.clone(),
    );
    // Collected so the inner build keeps its warnings for this instance to
    // report, naming itself, rather than printing them first.
    #[cfg(test)]
    ASSEMBLED.with(|count| count.set(count.get() + 1));
    let (built, _) = load_warnings::collected(|| builder.build(definition));
    let (runtime, _handles) = built?;
    let warnings = std::mem::take(&mut runtime.state.lock().unwrap().load_warnings);
    let started = Started {
        folded,
        starts: (!folded.is_empty()).then(|| declared_starts(factory, sample_rate)),
    };
    let (module, surface) =
        DevelopmentModule::started(&factory.name, runtime, &factory.definition, &started)?;
    Ok((module, surface, warnings))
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
/// that module take it, with the keys written that no other key of
/// `config` shares a target with (a shared target holds whichever is
/// written last, which the writes after the build decide); or `None` when
/// no value reaches one. A value one of its modules refuses is written to none of
/// them, as a live write to its control changes none of them.
fn with_starting_values(
    factory: &DevelopmentFactory,
    config: &Value,
    skip: &[&str],
    fold: Fold,
) -> Option<(Invention, Vec<String>)> {
    let (development, definition) = (&factory.name, &factory.definition);
    let values = config.as_object()?;
    let declared = Ranges::of(development, definition);
    let mut built = definition.clone();
    let mut folded = Vec::new();
    for (name, value) in values
        .iter()
        .filter(|(name, _)| !skip.contains(&name.as_str()))
    {
        let Some(value) = json_scalar(value) else {
            continue;
        };
        // Held within the range its control declares, as a write to it is;
        // a range the build refuses is reported by the build.
        let range = declared.get(name).ok().flatten();
        let value = ranges::held(value, range);
        let aliases = (definition.controls.iter()).filter(|alias| alias.name == *name);
        let folds: Option<Vec<_>> = aliases
            .map(|alias| {
                let folded = fold(&alias.module, &alias.control, value.clone())?;
                Some((alias, folded))
            })
            .collect();
        for (alias, value) in folds.into_iter().flatten() {
            let keys_of = |module_type: &str| factory.registry.config_keys(module_type);
            authored_document::write_control(
                &mut built,
                &alias.module,
                &alias.control,
                &value,
                keys_of,
            );
            if folded.last() != Some(name) {
                folded.push(name.clone());
            }
        }
    }
    if folded.is_empty() {
        return None;
    }
    let reaches = |name: &str, module: &str, control: &str| {
        (definition.controls.iter())
            .any(|alias| alias.name == name && alias.module == module && alias.control == control)
    };
    folded.retain(|name| {
        let shared = |alias: &&crate::invention::DevelopmentControl| {
            values
                .keys()
                .any(|other| other != name && reaches(other, &alias.module, &alias.control))
        };
        !(definition.controls.iter()).any(|alias| alias.name == *name && shared(&alias))
    });
    Some((built, folded))
}
