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
    let assemble = |starting: Starting| assemble(factory, sample_rate, starting);
    let as_written = || {
        let written = Starting::as_written(factory.definition.clone());
        assemble(written).map(|built| (built, Vec::new()))
    };
    let with_starting_values = |config, skip: &[&str], fold| {
        with_starting_values(factory, sample_rate, config, skip, fold)
    };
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
    let Some(starting) = with_starting_values(config, &skip, as_given) else {
        return as_written();
    };
    let folded = starting.folded.clone();
    // A value read only as its module is built (a sample instrument's
    // `groups`) cannot start elsewhere: the build it asked for refusing it
    // refuses the instance, before any other build loads what it would not.
    let read_at_build = |key: &String| read_at_build(factory, sample_rate).contains(key);
    let first = match assemble(starting) {
        Err(error) if folded.iter().any(read_at_build) => return Err(error),
        first => first,
    };
    if let Ok(built) = first {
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
        return match with_starting_values(config, &skip, as_given) {
            Some(starting) => {
                let folded = starting.folded.clone();
                match assemble(starting) {
                    Ok(built) => Ok((built, folded)),
                    Err(_) => as_written(),
                }
            }
            None => as_written(),
        };
    }
    let accepted = accepted_by_reached(factory, sample_rate, config);
    let accepted: Fold = &|module, control, value| accepted(module, control, value);
    match with_starting_values(config, &skip, accepted) {
        // The values each module takes, when they differ from those it
        // refused, may build where those did not.
        Some(starting)
            if !refuses_alike(&starting.definition, factory, sample_rate, config, &skip) =>
        {
            let folded = starting.folded.clone();
            match assemble(starting) {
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
    sample_rate: u32,
    config: &Value,
    skip: &[&str],
) -> bool {
    let as_given: Fold = &|_, _, value| Some(value);
    with_starting_values(factory, sample_rate, config, skip, as_given).is_some_and(|given| {
        let modules = given.definition.modules.iter().zip(&started.modules);
        modules.into_iter().all(|(a, b)| a.config == b.config)
    })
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
}

/// `factory`'s development built from `starting`'s definition, one of its
/// own.
fn assemble(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    starting: Starting,
) -> Result<Built, Box<dyn Error>> {
    let Starting {
        definition,
        folded,
        exposed,
    } = starting;
    let folded = folded.as_slice();
    let builder = InventionBuilder::with_registry_and_registered(
        sample_rate,
        factory.registry.clone(),
        factory.registered.clone(),
        factory.loaded.clone(),
    );
    // Collected so the inner build keeps its warnings for this instance to
    // report, naming itself, rather than printing them first.
    #[cfg(test)]
    {
        ASSEMBLED.with(|count| count.set(count.get() + 1));
        let exposed =
            definition.inputs.len() + definition.outputs.len() + definition.controls.len();
        ASSEMBLED_SIZES.with(|sizes| sizes.borrow_mut().push((definition.modules.len(), exposed)));
    }
    let (built, _) = load_warnings::collected(|| builder.build(definition));
    let (runtime, _handles) = built?;
    let warnings = std::mem::take(&mut runtime.state.lock().unwrap().load_warnings);
    let started = Started {
        folded,
        starts: (!folded.is_empty()).then(|| declared_starts(factory, sample_rate)),
        exposed: &exposed,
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
    let (development, definition) = (&factory.name, &factory.definition);
    let empty = serde_json::Map::new();
    let values = config.as_object().unwrap_or(&empty);
    let declared = Ranges::of(development, definition);
    let named = Entries::of(development, definition);
    let mut built = definition.clone();
    let mut folded = Vec::new();
    let mut exposed = Vec::new();
    let keys_of = |module_type: &str| factory.registry.config_keys(module_type);
    let mut write = |alias: &DevelopmentControl, value: ControlValue| {
        // A control reads a switch written as text; a config key does not.
        let reached = (definition.modules.iter()).find(|spec| spec.id == alias.module);
        let is_switch = reached.is_some_and(|spec| {
            (keys_of(&spec.module_type).iter())
                .any(|key| key.key == alias.control && key.kind == ConfigKind::Bool)
        });
        let value = match is_switch {
            true => value.coerced_to(&ControlKind::Bool),
            false => value,
        };
        let (module, control) = (&alias.module, &alias.control);
        authored_document::write_control(&mut built, module, control, &value, keys_of);
    };
    // Each entry's value: mapped when its entry maps the control.
    let handed = |alias: &DevelopmentControl, range, value: ControlValue| match value {
        ControlValue::Number(number) => match entry_map(development, alias, range) {
            Ok(Some(map)) => ControlValue::Number(map.forward(number)),
            _ => ControlValue::Number(number),
        },
        value => value,
    };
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
                let folded = fold(
                    &alias.module,
                    &alias.control,
                    handed(alias, range, value.clone()),
                )?;
                Some((alias, folded))
            })
            .collect();
        for (alias, value) in folds.into_iter().flatten() {
            write(alias, value);
            if folded.last() != Some(name) {
                folded.push(name.clone());
            }
        }
        if let (true, Ok(number)) = (folded.last() == Some(name), value.as_number()) {
            if named.mapped(name) {
                exposed.push((name.clone(), number));
            }
        }
    }
    let reaches = |name: &str, module: &str, control: &str| {
        (definition.controls.iter())
            .any(|alias| alias.name == name && alias.module == module && alias.control == control)
    };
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
        let range = declared.get(name).ok().flatten();
        let configured = |alias: &DevelopmentControl| {
            (values.keys())
                .any(|other| other != name && reaches(other, &alias.module, &alias.control))
        };
        let mapped = (definition.controls.iter()).filter(|alias| {
            alias.name == *name
                && (alias.target_range.is_some() || *unmapped_outside)
                && !configured(alias)
        });
        let folds: Option<Vec<_>> = mapped
            .map(|alias| {
                let value = handed(alias, range, ControlValue::Number(*start));
                Some((alias, fold(&alias.module, &alias.control, value)?))
            })
            .collect();
        if let Some(folds) = folds {
            for (alias, value) in folds {
                write(alias, value);
            }
            exposed.push((name.clone(), *start));
        }
    }
    if folded.is_empty() && exposed.is_empty() {
        return None;
    }
    folded.retain(|name| {
        let shared = |alias: &&DevelopmentControl| {
            values
                .keys()
                .any(|other| other != name && reaches(other, &alias.module, &alias.control))
        };
        !(definition.controls.iter()).any(|alias| alias.name == *name && shared(&alias))
    });
    Some(Starting {
        definition: built,
        folded,
        exposed,
    })
}
