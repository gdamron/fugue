//! What a development's exposed controls list: each name's metadata, built
//! from its entry and the inner control it reaches as the development
//! builds.

use std::collections::HashMap;

use crate::invention::DevelopmentControl;
use crate::{ControlMeta, ControlValue};

use super::ranges::{held, listed};

/// What an instance's config started a development's exposed controls at
/// apart from its definition: the keys folded into its inner modules
/// before the build (see `starting_values`), and the value its definition
/// starts each exposed control at (see `probe`), found only when some are.
/// A key the config did not fold starts as the definition does, so it
/// holds its declared default as built.
#[derive(Default)]
pub(super) struct Started<'a> {
    pub(super) folded: &'a [String],
    pub(super) starts: Option<&'a HashMap<String, ControlValue>>,
}

impl Started<'_> {
    /// The declared default of exposed control `key`, whose alias lists
    /// `source`: none when the config did not fold it (it holds its
    /// declared default as built); else its definition's start, or, where
    /// the probe found none (the definition leaves it to a module that
    /// cannot be built alone), the declared default of the alias's type.
    fn declared(&self, key: &str, source: &ControlMeta) -> Option<ControlValue> {
        if !self.folded.iter().any(|folded| folded == key) {
            return None;
        }
        let start = self.starts.and_then(|starts| starts.get(key));
        Some(start.unwrap_or_else(|| source.declared()).clone())
    }
}

/// What exposed control `control`, an entry whose name declares `range`,
/// lists, from `source`, what its inner control lists. Only a name's first
/// entry's listing is shown.
pub(super) fn listing(
    control: &DevelopmentControl,
    source: ControlMeta,
    range: Option<(f32, f32)>,
    payload: bool,
    started: &Started,
) -> ControlMeta {
    let default = held(source.default.clone(), range);
    let declared_default = match payload {
        true => None,
        false => started.declared(&control.name, &source),
    }
    .map(|declared| held(declared, range))
    .filter(|declared| *declared != default);
    ControlMeta {
        key: control.name.clone(),
        description: source.description,
        default,
        declared_default,
        kind: listed(source.kind, range),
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
