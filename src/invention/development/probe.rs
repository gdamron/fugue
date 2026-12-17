//! What a development's definition says of its exposed controls, found
//! without building it whole: which fire an event, and the value its
//! definition starts each at (its declared default), and which are read
//! only as the instance is built.
//!
//! Found once per development type, on the control thread, when an
//! instance first configures something, and shared by the factories
//! rebuilt from it: an alias into a nested development asks that
//! development's factory, and one into any other module asks that module,
//! built on its own at the definition's config to probe (loading none of
//! the recordings it would play). An instance that configures nothing asks nothing:
//! its controls start as its definition does.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::entries::entry_map;
use super::listing::in_name_terms;
use super::ranges::Ranges;
use super::{DevelopmentFactory, InventionBuilder};
use crate::invention::load_warnings;
use crate::invention::runtime::ControlSurfaceInstance;
use crate::traits::exact_number::json_scalar;
use crate::ControlValue;

/// What one probe of a definition found (see the module docs).
pub(crate) struct Probed {
    /// The exposed controls an alias of which fires an event, or `None`
    /// when a module cannot say (one that cannot be built on its own at the
    /// definition's config: an asset only its instances name, say); its
    /// instances then find their events on the built surface instead.
    events: Option<HashSet<String>>,
    /// The value the definition starts each exposed control at, by its
    /// first alias that can say, held within the control's declared range.
    /// A control none can say for is missing.
    starts: HashMap<String, ControlValue>,
    /// The exposed controls an alias of which is read only as its module is
    /// built (a sample instrument's `groups`).
    read_at_build: HashSet<String>,
}

/// The exposed controls of `factory`'s development an alias of which fires
/// an event (see [`Probed::events`]).
pub(super) fn event_names(
    factory: &DevelopmentFactory,
    sample_rate: u32,
) -> &Option<HashSet<String>> {
    &probed(factory, sample_rate).events
}

/// The exposed controls of `factory`'s development an alias of which is
/// read only as its module is built (see [`Probed::read_at_build`]).
pub(super) fn read_at_build(factory: &DevelopmentFactory, sample_rate: u32) -> &HashSet<String> {
    &probed(factory, sample_rate).read_at_build
}

/// The value `factory`'s definition starts each exposed control at (see
/// [`Probed::starts`]).
pub(super) fn declared_starts(
    factory: &DevelopmentFactory,
    sample_rate: u32,
) -> &HashMap<String, ControlValue> {
    &probed(factory, sample_rate).starts
}

fn probed(factory: &DevelopmentFactory, sample_rate: u32) -> &Probed {
    factory.probed.get_or_init(|| probe(factory, sample_rate))
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has probed a definition.
    pub(super) static PROBED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn probe(factory: &DevelopmentFactory, sample_rate: u32) -> Probed {
    #[cfg(test)]
    PROBED.with(|count| count.set(count.get() + 1));
    let definition = &factory.definition;
    let mut found = Probed {
        events: Some(HashSet::new()),
        starts: HashMap::new(),
        read_at_build: HashSet::new(),
    };
    if definition.controls.is_empty() {
        return found;
    }
    // The registry its modules build from: its own, unless it declares
    // developments of its own.
    let scoped;
    let registry = match definition.developments.is_empty() {
        true => &factory.registry,
        false => {
            let registered = factory.registered.lock().unwrap().clone();
            let built = InventionBuilder::with_registry_and_registered(
                sample_rate,
                factory.registry.for_validation(),
                Arc::new(Mutex::new(registered)),
                factory.loaded.clone(),
            )
            .register_developments_only(definition);
            match built {
                Ok(built) => scoped = built,
                Err(_) => {
                    found.events = None;
                    return found;
                }
            }
            &scoped
        }
    };
    let ranges = Ranges::of(&factory.name, definition);
    let mut probes: HashMap<&str, Option<Option<ControlSurfaceInstance>>> = HashMap::new();
    for alias in &definition.controls {
        let Some(spec) = (definition.modules.iter()).find(|spec| spec.id == alias.module) else {
            continue;
        };
        let (fires, start) = match registry.development(&spec.module_type) {
            // A nested development starts a control at what this
            // definition configures it to, else at what its own does.
            Some(nested) => (
                {
                    if read_at_build(nested, sample_rate).contains(&alias.control) {
                        found.read_at_build.insert(alias.name.clone());
                    }
                    (event_names(nested, sample_rate).as_ref())
                        .map(|events| events.contains(&alias.control))
                },
                (spec.config.get(&alias.control).and_then(json_scalar)).or_else(|| {
                    declared_starts(nested, sample_rate)
                        .get(&alias.control)
                        .cloned()
                }),
            ),
            None => {
                let probed = probes.entry(spec.id.as_str()).or_insert_with(|| {
                    let (built, _) = load_warnings::collected(|| {
                        registry.probe(&spec.module_type, sample_rate, &spec.config)
                    });
                    built.map(|built| built.control_surface)
                });
                match probed {
                    // A module that cannot be built alone starts the control
                    // at what the definition writes for it, else (left out
                    // here) at its type's declared default.
                    None => (None, spec.config.get(&alias.control).and_then(json_scalar)),
                    // A module with no surface fires nothing and starts
                    // nothing.
                    Some(surface) => (
                        Some((surface.as_ref()).is_some_and(|surface| {
                            let declared = surface.declaration(&alias.control);
                            if declared
                                .as_ref()
                                .is_some_and(|found| found.decl.read_at_build)
                            {
                                found.read_at_build.insert(alias.name.clone());
                            }
                            declared.is_some_and(|found| found.decl.event)
                        })),
                        (surface.as_ref())
                            .and_then(|surface| surface.get_control(&alias.control).ok()),
                    ),
                }
            }
        };
        // A module that cannot say leaves the events unknown, but the probe
        // goes on: the starts of the other aliases are still found.
        match fires {
            None => found.events = None,
            Some(true) => {
                if let Some(events) = &mut found.events {
                    events.insert(alias.name.clone());
                }
            }
            Some(false) => {}
        }
        // In the name's terms: mapped back when its entry maps it.
        if let Some(start) = start {
            let range = ranges.get(&alias.name).ok().flatten();
            let map = entry_map(&factory.name, alias, range).ok().flatten();
            (found.starts)
                .entry(alias.name.clone())
                .or_insert_with(|| in_name_terms(start, map, range));
        }
    }
    found
}
