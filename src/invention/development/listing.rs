//! What a development's exposed controls list: each name's metadata, built
//! from its entries and their inner controls as the development builds.
//!
//! A name lists its `range` and borrows the rest from its first entry's
//! inner control, unless that entry maps the name onto its control (a
//! `target_range`, see `entries`): its control is then in other units, so
//! the name borrows no description, unit, scale or step from it. Its
//! value, default and declared default are always in the name's own terms:
//! a mapped first entry's are mapped back into the name's range.

use std::collections::HashMap;

use crate::control_request::TargetMap;
use crate::invention::DevelopmentControl;
use crate::{ControlKind, ControlMeta, ControlValue, NumberHints};

use super::entries::Entries;
use super::ranges::{held, listed};

/// What an instance's config started a development's exposed controls at
/// apart from its definition: the keys folded into its inner modules
/// before the build (see `starting_values`), the value its definition
/// starts each exposed control at (see `probe`), found only when some are,
/// and the value each mapped control starts at where its mapped entries
/// were started there. A key the config did not fold starts as the
/// definition does, so it holds its declared default as built.
#[derive(Default)]
pub(super) struct Started<'a> {
    pub(super) folded: &'a [String],
    pub(super) starts: Option<&'a HashMap<String, ControlValue>>,
    pub(super) exposed: &'a [(String, f32)],
}

impl Started<'_> {
    /// The declared default of exposed control `key`: none when the config
    /// did not fold it (it holds its declared default as built); else its
    /// definition's start, or, where the probe found none (the definition
    /// leaves it to a module that cannot be built alone), `type_default`,
    /// the declared default of its alias's type in the name's terms.
    fn declared(
        &self,
        key: &str,
        type_default: impl FnOnce() -> ControlValue,
    ) -> Option<ControlValue> {
        if !self.folded.iter().any(|folded| folded == key) {
            return None;
        }
        let start = self.starts.and_then(|starts| starts.get(key));
        Some(start.cloned().unwrap_or_else(type_default))
    }

    /// The value mapped control `key` started at, where its mapped entries
    /// were started there.
    fn exposed(&self, key: &str) -> Option<f32> {
        let mut exposed = self.exposed.iter();
        exposed
            .find(|(name, _)| name == key)
            .map(|(_, start)| *start)
    }
}

/// `value`, a number an entry's inner control holds, in the name's terms:
/// mapped back through the entry's `map`, then held within `range`.
pub(super) fn in_name_terms(
    value: ControlValue,
    map: Option<TargetMap>,
    range: Option<(f32, f32)>,
) -> ControlValue {
    let value = match (map, value) {
        (Some(map), ControlValue::Number(number)) => ControlValue::Number(map.inverse(number)),
        (_, value) => value,
    };
    held(value, range)
}

/// What exposed control `control`, an entry of `development` whose name
/// declares `range`, lists, from `source`, what its inner control lists.
/// Only a name's first entry's listing is shown.
pub(super) fn listing(
    control: &DevelopmentControl,
    source: ControlMeta,
    (range, map): (Option<(f32, f32)>, Option<TargetMap>),
    named: &Entries,
    payload: bool,
    started: &Started,
) -> ControlMeta {
    let name = named.get(&control.name);
    let mapped = name.is_some_and(|name| name.mapped);
    let borrows = !name.is_some_and(|name| name.first_mapped);
    let type_default = || in_name_terms(source.declared().clone(), map, range);
    let default = match started.exposed(&control.name) {
        Some(start) if mapped => ControlValue::Number(start),
        _ => in_name_terms(source.default.clone(), map, range),
    };
    let declared_default = match payload {
        true => None,
        false => started.declared(&control.name, type_default),
    }
    .map(|declared| held(declared, range))
    .filter(|declared| *declared != default);
    let kind = match borrows {
        true => listed(source.kind, range),
        false => ControlKind::Number {
            min: range.map_or(0.0, |range| range.0),
            max: range.map_or(1.0, |range| range.1),
            hints: NumberHints::default(),
        },
    };
    ControlMeta {
        key: control.name.clone(),
        description: match borrows {
            true => source.description,
            false => String::new(),
        },
        default,
        declared_default,
        kind,
        read_only: source.read_only,
        event: source.event,
        // A control exposed under another name says so by that name: the
        // inner label names the inner key.
        label: (control.name == control.control)
            .then_some(source.label)
            .flatten(),
        option_labels: source.option_labels,
        widget: source.widget,
    }
}
