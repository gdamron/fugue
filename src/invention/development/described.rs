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

use std::collections::{HashMap, HashSet};

use super::entries::{entry_map, Entries};
use super::listing::{listing, Started};
use super::ranges::{self, Ranges};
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
    // What each inner module lists, read once however many names reach it,
    // and what each nested development lists, once however many instances.
    let mut surfaces: HashMap<&str, Vec<ControlMeta>> = HashMap::new();
    let mut developments: HashMap<&str, Vec<ControlMeta>> = HashMap::new();
    let mut listed = Vec::new();
    let mut seen = HashSet::new();
    for control in &definition.controls {
        if !seen.insert(control.name.as_str()) {
            continue;
        }
        let Some(spec) = (definition.modules.iter()).find(|spec| spec.id == control.module) else {
            continue;
        };
        let inner = surfaces.entry(spec.id.as_str()).or_insert_with(|| {
            let nested = (definition.developments.iter())
                .find(|development| development.name == spec.module_type)
                .and_then(|development| development.definition.as_deref());
            match nested {
                // As the nested development lists them, starting at what
                // this definition configures, held in their ranges as the
                // build holds them.
                Some(nested) => {
                    let declared = Ranges::of(&spec.module_type, nested);
                    let mut inner = (developments.entry(spec.module_type.as_str()))
                        .or_insert_with(|| exposed_controls(&spec.module_type, nested, sample_rate))
                        .clone();
                    for meta in &mut inner {
                        let start = spec.config.get(&meta.key).and_then(json_scalar);
                        if let Some(start) = start {
                            let range = declared.get(&meta.key).ok().flatten();
                            meta.default = ranges::held(start, range);
                        }
                    }
                    inner
                }
                None => {
                    let (built, _) = load_warnings::collected(|| {
                        registry.probe(&spec.module_type, sample_rate, &spec.config)
                    });
                    (built.and_then(|built| built.control_surface))
                        .map(|surface| surface.controls())
                        .unwrap_or_default()
                }
            }
        });
        let Some(source) = (inner.iter()).find(|meta| meta.key == control.control) else {
            continue;
        };
        let range = ranges.get(&control.name).ok().flatten();
        let map = entry_map(name, control, range).ok().flatten();
        let started = Started::default();
        listed.push(listing(
            control,
            source.clone(),
            (range, map),
            &named,
            false,
            &started,
        ));
    }
    listed
}
