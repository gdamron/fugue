//! Which of a document's sample instrument recordings it would load, read
//! from the document alone, without building it: a host that fetches the
//! recordings before the engine asks for them (a browser page) fetches only
//! those.
//!
//! An instrument's `groups` setting is read as it is built (see the module
//! docs), from its own config or from the instance of the development it
//! sits in, which sets it under a name of its own. This follows those
//! settings down through the developments a document writes in, and those
//! a host finds for it (one named by package reference). Where it cannot
//! tell, it counts a recording as loaded.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::config::ALL_GROUPS;
use super::TYPE_ID;

/// Developments nest at most this deep here; deeper ones are not followed.
const MAX_DEPTH: usize = 16;

/// The most it reads (modules, zones, config keys, exposed controls and
/// declared developments), counting each instance's again: past it, it
/// stops and leaves nothing out.
const MAX_MODULES: usize = 20_000;

/// The recordings a document's sample instruments name in their zones.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ZoneRecordings {
    /// Those a zone that can sound names: the document loads them.
    pub loaded: BTreeSet<String>,
    /// Those only zones that cannot sound name, in every instrument that
    /// names them: the document loads none of them.
    pub left_out: BTreeSet<String>,
}

/// The recordings the sample instruments of `document`, an invention
/// document with the developments it uses written in, would load, and
/// those they leave out.
pub fn zone_recordings(document: &Value) -> ZoneRecordings {
    zone_recordings_with(document, |_| None)
}

/// [`zone_recordings`], finding a development's definition that is not
/// written in (one named by reference) with `definition`, given the entry
/// of a document's `developments` that names it.
pub fn zone_recordings_with<'a>(
    document: &'a Value,
    definition: impl Fn(&'a Value) -> Option<&'a Value>,
) -> ZoneRecordings {
    let mut walk = Walk {
        definition: &definition,
        modules: 0,
        blind: false,
        found: ZoneRecordings::default(),
    };
    walk.document(document, &BTreeMap::new(), &BTreeMap::new(), 0);
    let mut found = walk.found;
    // What it could not read may play any recording, so none is left out.
    if walk.blind || walk.modules > MAX_MODULES {
        found.left_out.clear();
    }
    let loaded = found.loaded.clone();
    found
        .left_out
        .retain(|recording| !loaded.contains(recording));
    found
}

/// The definitions written into a document, by the name it uses them as.
type Scope<'a> = BTreeMap<&'a str, &'a Value>;

/// What an enclosing instance sets on each inner module, by module id.
type Settings = BTreeMap<String, Map<String, Value>>;

/// One reading of a document, counting the modules and zones it reads.
struct Walk<'d, 'a> {
    definition: &'d dyn Fn(&'a Value) -> Option<&'a Value>,
    modules: usize,
    /// Whether a development's definition was not found, or nested too deep.
    blind: bool,
    found: ZoneRecordings,
}

impl<'a> Walk<'_, 'a> {
    /// Counts `work` more read, saying whether the reading is past its budget.
    fn over(&mut self, work: usize) -> bool {
        self.modules += work;
        self.modules > MAX_MODULES
    }

    fn document(
        &mut self,
        document: &'a Value,
        outer: &Scope<'a>,
        settings: &Settings,
        depth: usize,
    ) {
        let developments = document.get("developments").and_then(Value::as_array);
        if self.over(outer.len() + developments.map_or(0, Vec::len)) {
            return;
        }
        let mut scope = outer.clone();
        for development in developments.into_iter().flatten() {
            let name = development.get("name").and_then(Value::as_str);
            let definition =
                (development.get("definition")).or_else(|| (self.definition)(development));
            match (name, definition) {
                // A name declared again as something else resolves by the
                // order of declaration in the builder, which this does not
                // follow.
                (Some(name), Some(definition)) if scope.contains_key(name) => {
                    self.blind |= scope[name] != definition;
                }
                (Some(name), Some(definition)) => {
                    scope.insert(name, definition);
                }
                _ => self.blind = true,
            }
        }
        for module in (document.get("modules").and_then(Value::as_array))
            .into_iter()
            .flatten()
        {
            let keys = module.get("config").and_then(Value::as_object);
            if self.over(1 + keys.map_or(0, Map::len)) {
                return;
            }
            let (Some(id), Some(kind)) = (
                module.get("id").and_then(Value::as_str),
                module.get("type").and_then(Value::as_str),
            ) else {
                continue;
            };
            let mut config = (module.get("config").and_then(Value::as_object))
                .cloned()
                .unwrap_or_default();
            if let Some(set) = settings.get(id) {
                if self.over(set.len()) {
                    return;
                }
                config.extend(set.clone());
            }
            if kind == TYPE_ID {
                let zones = config.get("zones").and_then(Value::as_array);
                if self.over(zones.map_or(0, Vec::len)) {
                    return;
                }
                instrument(&config, &mut self.found);
            } else if let Some(definition) = scope.get(kind) {
                if depth >= MAX_DEPTH {
                    self.blind = true;
                    continue;
                }
                let controls = definition.get("controls").and_then(Value::as_array);
                if self.over(controls.map_or(0, Vec::len)) {
                    return;
                }
                let inner = inner_settings(definition, &config);
                self.document(definition, &scope, &inner, depth + 1);
            }
        }
    }
}

/// What an instance configured as `config` sets on its definition's inner
/// modules: each key it sets, under each control its definition exposes
/// that key as.
fn inner_settings(definition: &Value, config: &Map<String, Value>) -> Settings {
    let mut settings = Settings::new();
    for control in (definition.get("controls").and_then(Value::as_array))
        .into_iter()
        .flatten()
    {
        let field = |key| control.get(key).and_then(Value::as_str);
        let (Some(name), Some(module), Some(inner)) =
            (field("name"), field("module"), field("control"))
        else {
            continue;
        };
        if let Some(value) = config.get(name) {
            (settings.entry(module.to_string()).or_default())
                .insert(inner.to_string(), value.clone());
        }
    }
    settings
}

/// Sorts the recordings of one instrument configured as `config`.
fn instrument(config: &Map<String, Value>, found: &mut ZoneRecordings) {
    let zones = (config.get("zones").and_then(Value::as_array)).map_or(&[][..], Vec::as_slice);
    let group = |zone: &Value| {
        zone.get("group")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    // A name no zone carries refuses the piece; counted as every zone.
    let chosen = (config.get("groups").and_then(Value::as_str))
        .filter(|name| *name != ALL_GROUPS)
        .filter(|name| {
            zones
                .iter()
                .any(|zone| group(zone).as_deref() == Some(*name))
        });
    for (index, zone) in zones.iter().enumerate() {
        let written = config
            .get(&format!("asset.{index}"))
            .and_then(Value::as_str);
        let Some(recording) = written.or_else(|| zone.get("asset").and_then(Value::as_str)) else {
            continue;
        };
        let sounds = chosen.is_none() || group(zone).is_none() || group(zone).as_deref() == chosen;
        match sounds {
            true => found.loaded.insert(recording.to_string()),
            false => found.left_out.insert(recording.to_string()),
        };
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::{zone_recordings, ZoneRecordings};

    /// An instrument whose zones are grouped `arco`, `pizz` and none.
    fn strings(groups: Option<&str>) -> Value {
        let mut config = json!({ "zones": [
            { "root_note": 60, "asset": "a.wav", "group": "arco" },
            { "root_note": 60, "asset": "p.wav", "group": "pizz" },
            { "root_note": 90, "asset": "x.wav" },
        ] });
        if let Some(groups) = groups {
            config["groups"] = groups.into();
        }
        json!({ "id": "strings", "type": "sample_instrument", "config": config })
    }

    fn set(names: &[&str]) -> std::collections::BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn listed(modules: Value, developments: Value) -> ZoneRecordings {
        zone_recordings(&json!({ "modules": modules, "developments": developments }))
    }

    #[test]
    fn a_named_group_leaves_out_the_other_groups_recordings() {
        let found = listed(json!([strings(Some("pizz"))]), json!([]));
        assert_eq!(found.loaded, set(&["p.wav", "x.wav"]));
        assert_eq!(found.left_out, set(&["a.wav"]));
        for groups in [None, Some("all"), Some("col legno")] {
            let found = listed(json!([strings(groups)]), json!([]));
            assert_eq!(
                found.loaded,
                set(&["a.wav", "p.wav", "x.wav"]),
                "{groups:?}"
            );
            assert!(found.left_out.is_empty());
        }
    }

    #[test]
    fn an_instance_sets_the_group_under_its_development_s_name() {
        let bowed = json!({
            "modules": [strings(None)],
            "controls": [{ "name": "playing", "module": "strings", "control": "groups" }]
        });
        let nested = json!({
            "developments": [{ "name": "bowed", "definition": bowed }],
            "modules": [{ "id": "inner", "type": "bowed" }],
            "controls": [{ "name": "style", "module": "inner", "control": "playing" }]
        });
        let developments = json!([
            { "name": "bowed", "definition": bowed },
            { "name": "section", "definition": nested }
        ]);
        let found = listed(
            json!([
                { "id": "one", "type": "bowed", "config": { "playing": "arco" } },
                { "id": "two", "type": "section", "config": { "style": "arco" } }
            ]),
            developments.clone(),
        );
        assert_eq!(found.loaded, set(&["a.wav", "x.wav"]));
        assert_eq!(found.left_out, set(&["p.wav"]));
        // Another instance playing pizz loads pizz's too.
        let found = listed(
            json!([
                { "id": "one", "type": "bowed", "config": { "playing": "arco" } },
                { "id": "two", "type": "section", "config": { "style": "pizz" } }
            ]),
            developments,
        );
        assert_eq!(found.loaded, set(&["a.wav", "p.wav", "x.wav"]));
        assert!(found.left_out.is_empty());
    }

    #[test]
    fn a_development_named_by_reference_is_found_by_the_host() {
        let bowed = json!({
            "modules": [strings(None)],
            "controls": [{ "name": "playing", "module": "strings", "control": "groups" }]
        });
        let document = json!({
            "developments": [{ "name": "bowed", "ref": { "package": "test.bowed" } }],
            "modules": [{ "id": "one", "type": "bowed", "config": { "playing": "pizz" } }]
        });
        let found = super::zone_recordings_with(&document, |entry| {
            (entry["ref"]["package"] == "test.bowed").then_some(&bowed)
        });
        assert_eq!(found.left_out, set(&["a.wav"]));
        assert!(zone_recordings(&document).loaded.is_empty());
    }

    #[test]
    fn a_development_name_declared_again_hides_nothing() {
        let bowed = |groups| json!({ "modules": [strings(groups)] });
        let wrapper = json!({ "name": "wrapper", "definition": {
            "developments": [{ "name": "bowed", "definition": bowed(Some("arco")) }],
            "modules": [{ "id": "inner", "type": "bowed" }]
        }});
        let outer = json!({ "name": "bowed", "definition": bowed(Some("pizz")) });
        // The builder plays the wrapper's own `bowed` when the wrapper is
        // declared first, and the outer one when it comes second.
        for developments in [[&wrapper, &outer], [&outer, &wrapper]] {
            let document = json!({
                "developments": developments,
                "modules": [{ "id": "w", "type": "wrapper" }]
            });
            assert!(zone_recordings(&document).left_out.is_empty());
        }
        let lost = json!({
            "developments": [{ "name": "lost", "ref": { "package": "x" } }],
            "modules": [strings(Some("pizz"))]
        });
        assert!(zone_recordings(&lost).left_out.is_empty());
    }

    #[test]
    fn past_its_depth_it_leaves_nothing_out() {
        let mut level = json!({ "modules": [strings(Some("arco"))] });
        for depth in 0..17 {
            let below = format!("level{depth}");
            level = json!({
                "developments": [{ "name": below, "definition": level }],
                "modules": [{ "id": "a", "type": below }]
            });
        }
        level["modules"]
            .as_array_mut()
            .unwrap()
            .push(strings(Some("pizz")));
        assert!(zone_recordings(&level).left_out.is_empty());
    }

    #[test]
    fn past_its_budget_in_zones_it_leaves_nothing_out() {
        let mut many = strings(Some("pizz"));
        let zone = json!({ "root_note": 60, "asset": "a.wav", "group": "arco" });
        let zones = many["config"]["zones"].as_array_mut().unwrap();
        zones.extend(std::iter::repeat_n(zone, 20_000));
        assert!(zone_recordings(&json!({ "modules": [many] }))
            .left_out
            .is_empty());
    }

    #[test]
    fn past_its_budget_it_leaves_nothing_out() {
        // Each level plays the one below twice: 2^15 instruments in all.
        let mut level = json!({ "modules": [strings(Some("pizz"))] });
        for depth in 0..15 {
            let below = format!("level{depth}");
            level = json!({
                "developments": [{ "name": below, "definition": level }],
                "modules": [{ "id": "a", "type": below }, { "id": "b", "type": below }]
            });
        }
        let found = zone_recordings(&level);
        assert!(found.left_out.is_empty());
        assert!(found.loaded.contains("p.wav"));
    }

    #[test]
    fn a_recording_written_to_a_zone_is_the_one_it_loads() {
        let mut instrument = strings(Some("arco"));
        instrument["config"]["asset.0"] = "b.wav".into();
        instrument["config"]["asset.1"] = "q.wav".into();
        let found = listed(json!([instrument]), json!([]));
        assert_eq!(found.loaded, set(&["b.wav", "x.wav"]));
        assert_eq!(found.left_out, set(&["q.wav"]));
    }
}
