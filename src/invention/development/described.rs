//! What a development's exposed controls list, found without building it
//! whole: for a catalog to describe an instrument before anything loads it.
//!
//! Each name lists what the built development lists for it (see
//! `listing`): its range (the narrower one its entries declare), default,
//! unit and description, borrowed from its first entry's inner control.
//! That control is read from its module built on its own at the
//! definition's config to probe, loading none of the recordings it would
//! play, or, inside a nested development, from what that development lists.
//! A name whose inner control cannot be read so is left out.

use std::collections::HashSet;

use super::entries::{entry_map, Entries};
use super::listing::{listing, Started};
use super::ranges::Ranges;
use crate::invention::load_warnings;
use crate::traits::exact_number::json_scalar;
use crate::{ControlMeta, Invention, ModuleRegistry};

/// What each control `definition`, the development `name`, exposes lists,
/// in the order it declares them, each name once. Its nested developments
/// must be declared inline (as a catalog prepares a definition).
pub(crate) fn exposed_controls(
    name: &str,
    definition: &Invention,
    sample_rate: u32,
) -> Vec<ControlMeta> {
    let registry = ModuleRegistry::default();
    let ranges = Ranges::of(name, definition);
    let named = Entries::of(name, definition);
    if named.check().is_err() {
        return Vec::new();
    }
    let mut listed = Vec::new();
    let mut seen = HashSet::new();
    for control in &definition.controls {
        if !seen.insert(control.name.as_str()) {
            continue;
        }
        let Some(spec) = (definition.modules.iter()).find(|spec| spec.id == control.module) else {
            continue;
        };
        let nested = (definition.developments.iter())
            .find(|development| development.name == spec.module_type)
            .and_then(|development| development.definition.as_deref());
        let source = match nested {
            // As the nested development lists it, starting at what this
            // definition configures it to.
            Some(nested) => {
                let inner = exposed_controls(&spec.module_type, nested, sample_rate);
                (inner.into_iter().find(|meta| meta.key == control.control)).map(|mut meta| {
                    if let Some(start) = spec.config.get(&control.control).and_then(json_scalar) {
                        meta.default = start;
                    }
                    meta
                })
            }
            None => {
                let (built, _) = load_warnings::collected(|| {
                    registry.probe(&spec.module_type, sample_rate, &spec.config)
                });
                (built.and_then(|built| built.control_surface)).and_then(|surface| {
                    (surface.controls().into_iter()).find(|meta| meta.key == control.control)
                })
            }
        };
        let Some(source) = source else {
            continue;
        };
        let range = ranges.get(&control.name).ok().flatten();
        let map = entry_map(name, control, range).ok().flatten();
        let started = Started::default();
        listed.push(listing(
            control,
            source,
            (range, map),
            &named,
            false,
            &started,
        ));
    }
    listed
}
