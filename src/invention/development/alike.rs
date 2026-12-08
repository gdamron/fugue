//! The exposed controls a development reaches on several inner modules
//! built alike, as a voices instance reaches every voice: when the
//! development's rules are fixed at build, the first of them checks a
//! write for all, so a write to a sixteen-voice instance costs a check what
//! a write to one voice does.

use std::collections::HashSet;

use super::control_surface::AliasedControl;
use crate::Invention;

/// The names in `controls` with more than one entry whose entries all reach
/// the same inner control of modules of one type and one config, none
/// mapping the value it is handed. With the development's rules fixed at
/// build (see [`crate::traits::ControlSurface::rules_fixed_at_build`]),
/// every check of a write reads the same on each of those modules.
pub(super) fn alike_names(definition: &Invention, controls: &[AliasedControl]) -> HashSet<String> {
    let spec = |id: &str| (definition.modules.iter()).find(|spec| spec.id == id);
    let mut names = HashSet::new();
    let mut seen = HashSet::new();
    for first in controls {
        let name = first.meta.key.as_str();
        if !seen.insert(name) {
            continue;
        }
        let Some(model) = spec(&first.module_id) else {
            continue;
        };
        let mut entries = (controls.iter()).filter(|entry| entry.meta.key == name);
        let mut count = 0;
        let alike = entries.all(|entry| {
            count += 1;
            let built = spec(&entry.module_id).is_some_and(|spec| {
                spec.module_type == model.module_type && spec.config == model.config
            });
            built && entry.key == first.key && !entry.maps()
        });
        if alike && count > 1 {
            names.insert(name.to_string());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::control_surface::DevelopmentControlSurface;
    use super::super::retarget::InnerOrder;
    use crate::invention::builder::InventionBuilder;
    use crate::invention::manual_backend::SAMPLE_RATE;
    use crate::Invention;

    fn alike(definition: serde_json::Value) -> Vec<String> {
        let definition: Invention = serde_json::from_value(definition).unwrap();
        let (runtime, _) = InventionBuilder::new(SAMPLE_RATE)
            .build(definition.clone())
            .unwrap();
        let order = InnerOrder {
            ids: Vec::new(),
            routes: Vec::new(),
            group_of: Vec::new(),
            groups: 0,
        };
        let directory = runtime.control_surfaces.clone();
        let surface = DevelopmentControlSurface::new(
            "d",
            &definition,
            directory,
            None,
            order,
            &Default::default(),
        )
        .unwrap();
        let mut names: Vec<String> = surface.alike.iter().cloned().collect();
        names.sort();
        names
    }

    #[test]
    fn only_a_name_reaching_one_control_of_modules_built_alike_is_checked_once() {
        let names = alike(json!({
            "version": "1.0.0",
            "modules": [
                { "id": "a", "type": "filter", "config": { "cutoff": 1000.0 } },
                { "id": "b", "type": "filter", "config": { "cutoff": 1000.0 } },
                { "id": "c", "type": "filter", "config": { "cutoff": 500.0 } },
                { "id": "o", "type": "oscillator" }
            ],
            "connections": [],
            "controls": [
                { "name": "both", "module": "a", "control": "cutoff" },
                { "name": "both", "module": "b", "control": "cutoff" },
                { "name": "differ", "module": "a", "control": "cutoff" },
                { "name": "differ", "module": "c", "control": "cutoff" },
                { "name": "keys", "module": "a", "control": "cutoff" },
                { "name": "keys", "module": "b", "control": "resonance" },
                { "name": "one", "module": "o", "control": "frequency" }
            ]
        }));
        assert_eq!(names, ["both"]);
    }

    #[test]
    fn a_development_whose_rules_a_value_changes_checks_every_entry() {
        let names = alike(json!({
            "version": "1.0.0",
            "modules": [
                { "id": "a", "type": "melody" },
                { "id": "b", "type": "melody" }
            ],
            "connections": [],
            "controls": [
                { "name": "steps", "module": "a", "control": "degree_count" },
                { "name": "steps", "module": "b", "control": "degree_count" }
            ]
        }));
        assert!(names.is_empty(), "{names:?}");
    }
}
