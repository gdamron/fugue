//! The registry-wide interface convention guard (see `docs/module-design.md`,
//! "Interface naming"). It builds every built-in type and checks the names it
//! exposes: its inputs, outputs, declared controls, audio-thread control table
//! and declared config keys.
//!
//! Not checked: whether an input sharing a control's name overrides it, units
//! and roles (seconds unsuffixed, `_beats`, verbs only for events), and nested
//! config fields (`zones[].root`).

use crate::interface_naming::naming_problems;
use crate::module_config::tests::probe::ProbeFactory;
use crate::module_config::tests::registry::{eight_frame_wav, UNBUILDABLE};
use crate::ModuleRegistry;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Where a type exposes a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Input,
    Output,
    Control,
    /// The module's audio-thread control table (`Module::controls`).
    Table,
    Config,
}

/// A broken rule: the type, the name it is filed under (see [`family`]),
/// and why.
type Violation = (String, String, String);

/// The name a violation is filed under, so one exception covers a whole
/// family: `level.3` is `level.N`, and `in12` (digits glued on) is `in<N>`.
fn family(name: &str) -> String {
    if let Some((stem, _)) = name.split_once('.') {
        return format!("{stem}.N");
    }
    let word = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let last = word.rsplit('_').next().unwrap_or(word);
    let glued = word.len() < name.len() && !last.is_empty() && last != "x" && last != "d";
    if glued {
        format!("{word}<N>")
    } else {
        name.to_string()
    }
}

/// The config `type_id` is built from: the config harness's, with a sample
/// slot for the sample modules so their indexed controls exist.
fn base_config(type_id: &str) -> Value {
    let asset = json!({ "path": eight_frame_wav() });
    match type_id {
        "sample_kit" => json!({ "samples": [{ "key": 36, "asset": asset }] }),
        "sample_instrument" => json!({ "zones": [{ "root_note": 60, "asset": asset }] }),
        _ => crate::module_config::tests::registry::base_config(type_id),
    }
}

/// The names `type_id` exposes, built from [`base_config`].
fn interface(registry: &ModuleRegistry, type_id: &str) -> Result<Vec<(Kind, String)>, String> {
    let built = registry
        .for_validation()
        .build(type_id, 48_000, &base_config(type_id))
        .map_err(|error| error.to_string())?;
    let module = built.module.module();
    let mut names: Vec<(Kind, String)> = Vec::new();
    names.extend(module.inputs().iter().map(|n| (Kind::Input, n.to_string())));
    names.extend(
        module
            .outputs()
            .iter()
            .map(|n| (Kind::Output, n.to_string())),
    );
    if let Some(surface) = &built.control_surface {
        names.extend(
            surface
                .controls()
                .into_iter()
                .map(|m| (Kind::Control, m.key)),
        );
    }
    names.extend(module.controls().into_iter().map(|m| (Kind::Table, m.key)));
    let config = registry.config_keys(type_id).iter();
    names.extend(config.map(|key| (Kind::Config, key.key.to_string())));
    Ok(names)
}

/// The names one type exposes, and the rules they were found to break.
struct Checked<'a> {
    type_id: &'a str,
    names: &'a [(Kind, String)],
    found: BTreeSet<Violation>,
}

/// Every rule `type_id` breaks.
fn check_type(registry: &ModuleRegistry, type_id: &str) -> Vec<Violation> {
    let names = interface(registry, type_id);
    let mut checked = Checked {
        type_id,
        names: names.as_deref().unwrap_or_default(),
        found: BTreeSet::new(),
    };
    if let Err(error) = &names {
        checked.push("*", format!("base config refused: {error}"));
    } else {
        checked.spelling();
        checked.indices();
        checked.sides();
        checked.modulation_depths();
        checked.config_against_controls();
        checked.table_against_controls();
        checked.closed_config(registry);
    }
    checked.found.into_iter().collect()
}

impl<'a> Checked<'a> {
    fn push(&mut self, name: &str, why: String) {
        self.found
            .insert((self.type_id.to_string(), family(name), why));
    }

    fn of(&self, kind: Kind) -> BTreeSet<&'a str> {
        let names = self.names.iter().filter(|(k, _)| *k == kind);
        names.map(|(_, name)| name.as_str()).collect()
    }

    /// Spelling and banned tokens.
    fn spelling(&mut self) {
        for (kind, name) in self.names {
            for problem in naming_problems(name) {
                self.push(name, format!("{kind:?} '{}' {problem}", family(name)));
            }
        }
    }

    /// Indices run from 0 with no gaps.
    fn indices(&mut self) {
        for kind in [Kind::Input, Kind::Output, Kind::Control] {
            let mut families: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
            for (stem, index) in (self.of(kind).iter()).filter_map(|name| name.split_once('.')) {
                let index = index.parse().unwrap_or(usize::MAX);
                families.entry(stem).or_default().push(index);
            }
            for (stem, mut indices) in families {
                indices.sort_unstable();
                if indices.iter().enumerate().any(|(n, index)| n != *index) {
                    let why = format!("{kind:?} indices skip or miss 0");
                    self.push(&format!("{stem}.N"), why);
                }
            }
        }
    }

    /// A left port has its right, and a right port its left.
    fn sides(&mut self) {
        for kind in [Kind::Input, Kind::Output] {
            let ports = self.of(kind);
            for (side, other) in [("_left", "_right"), ("_right", "_left")] {
                for stem in ports.iter().filter_map(|port| port.strip_suffix(side)) {
                    let (port, pair) = (format!("{stem}{side}"), format!("{stem}{other}"));
                    if !ports.contains(pair.as_str()) {
                        self.push(&port, format!("{kind:?} '{port}' has no {pair}"));
                    }
                }
            }
        }
    }

    /// A modulation input has its depth control, and a depth its input.
    fn modulation_depths(&mut self) {
        let (inputs, controls) = (self.of(Kind::Input), self.of(Kind::Control));
        for input in inputs.iter().filter(|input| input.ends_with("_mod")) {
            if !controls.contains(format!("{input}_depth").as_str()) {
                self.push(
                    input,
                    format!("input '{input}' has no {input}_depth control"),
                );
            }
        }
        for control in &controls {
            let input = control.strip_suffix("_depth").unwrap_or_default();
            if input.ends_with("_mod") && !inputs.contains(input) {
                self.push(control, format!("control '{control}' has no {input} input"));
            }
        }
    }

    /// A config key is spelled as the control it sets.
    fn config_against_controls(&mut self) {
        let controls = self.of(Kind::Control);
        let stems: BTreeSet<&str> = (controls.iter())
            .filter_map(|control| Some(control.split_once('.')?.0))
            .collect();
        for key in self.of(Kind::Config).difference(&controls) {
            let respelled = controls.iter().find(|control| {
                *key == format!("{}_{control}", self.type_id)
                    || key.strip_suffix("_json") == Some(control)
                    || key.strip_suffix("_enabled") == Some(control)
                    || **control == format!("{key}_json")
            });
            if let Some(control) = respelled {
                self.push(key, format!("config '{key}' respells control '{control}'"));
            }
            for stem in &stems {
                if key.ends_with(&format!("_{stem}s")) {
                    let why = format!("config '{key}' is the array of {stem}.N, so is {stem}s");
                    self.push(key, why);
                }
            }
        }
    }

    /// The audio-thread table declares nothing the controls don't.
    fn table_against_controls(&mut self) {
        for name in self.of(Kind::Table).difference(&self.of(Kind::Control)) {
            let why = format!("'{name}' is in the audio-thread table, not the controls");
            self.push(name, why);
        }
    }

    /// An undeclared key is refused, naming type and key.
    fn closed_config(&mut self, registry: &ModuleRegistry) {
        let mut config = base_config(self.type_id);
        config["not_a_declared_key"] = json!(0);
        let refusal = format!("{} config has no key 'not_a_declared_key'", self.type_id);
        match registry
            .for_validation()
            .build(self.type_id, 48_000, &config)
        {
            Err(error) if error.to_string().contains(&refusal) => {}
            Err(error) => self.push("*", format!("an undeclared key gave: {error}")),
            Ok(_) => self.push("*", "config is open: an undeclared key builds".to_string()),
        }
    }
}

/// Every rule a type of `registry` breaks.
fn check_registry(registry: &ModuleRegistry) -> Vec<Violation> {
    let mut types: Vec<&str> = registry.types().collect();
    types.sort_unstable();
    types
        .into_iter()
        .filter(|type_id| UNBUILDABLE.iter().all(|(id, _)| id != type_id))
        .flat_map(|type_id| check_type(registry, type_id))
        .collect()
}

#[test]
fn every_module_type_follows_the_interface_convention() {
    let broken: Vec<String> = check_registry(&ModuleRegistry::default())
        .iter()
        .map(|(type_id, name, why)| format!("{type_id}'s {name}: {why}"))
        .collect();
    let broken = broken.join("\n");
    assert!(broken.is_empty(), "Rename to the convention:\n{broken}");
}

#[test]
fn the_guard_catches_a_type_that_breaks_the_rules() {
    let mut registry = ModuleRegistry::new();
    registry.register(ProbeFactory);
    let names: BTreeSet<String> = check_registry(&registry).into_iter().map(|v| v.1).collect();
    // The probe is an oscillator with an `hz` key, which names a unit
    // rather than the musical quantity.
    assert!(names.contains("hz"), "hz not caught in {names:?}");
}
