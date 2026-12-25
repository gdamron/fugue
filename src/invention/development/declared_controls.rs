//! A development's exposed controls that reach declared inner controls.
//!
//! An exposed key aliases one or more inner controls (an explicit fan-out:
//! one `decay` reaching every voice). When any of them is declared, the key
//! is declared on the development too, with that first declared alias's
//! kind: a write to it is one request for the development, applied on the
//! audio thread by fanning out to every declared alias. Undeclared aliases
//! (host state, such as an agent's prompt) are written by the
//! development's surface directly. The inner declared surfaces are bound to
//! [`Route::Inner`]: their modules are reached only through the
//! development.
//!
//! A declaration states exactly what its module accepts, and a development
//! is no exception: every later declared alias of a key must take every
//! value its first one does (see [`takes_all`]), or the development fails
//! to build. So the alias taking the fewest values is listed first (a
//! choice with the fewest options, the narrowest integer range).
//!
//! A payload key reaches exactly one inner payload control: its payload is
//! handed on whole, and the one value it replaces is retired. A payload
//! that loads what its value names (`loads_on_write`, a sample file) is the
//! exception: it may reach several, each built and retired on its own (see
//! `fan_out`).
//!
//! [`takes_all`]: super::alias_values::takes_all

use std::sync::Arc;

use indexmap::IndexMap;

use crate::control_request::{
    apply_declared, take_automation, ControlCells, ControlIndex, ControlTable, DeclKind, Refusal,
    RtValue, TargetMap,
};
use crate::invention::declared::Route;
use crate::invention::runtime::ControlSurfaceInstance;
use crate::payload::{Payload, Retired};
use crate::GraphModule;

use super::alias_values::convert;
use super::fan_out::apply_fanned_out;

mod building;
mod seed;
mod voice_alias;

pub(super) use building::SharedPayload;

/// The declared aliases behind each of a development's declared controls.
pub(super) struct DevelopmentControls {
    table: ControlTable,
    cells: Arc<ControlCells>,
    /// Per declared control, in table order.
    exposed: Box<[Exposed]>,
}

/// What a declared control does with a value written to it.
struct Exposed {
    /// The inner controls that take it, in entry order.
    aliases: Vec<Alias>,
    /// The range it declares (see `ranges`), which it holds each write
    /// within before its aliases take it.
    range: Option<(f32, f32)>,
    /// Whether an alias maps it (see `entries`), so it keeps its own value
    /// in its cell rather than read it from its first alias.
    mapped: bool,
}

/// `value` held within `range`, when it is a number that has one.
#[inline]
fn held(value: RtValue, range: Option<(f32, f32)>) -> RtValue {
    match (range, value) {
        (Some((min, max)), RtValue::F32(number)) => RtValue::F32(number.max(min).min(max)),
        _ => value,
    }
}

/// One inner declared control an exposed key reaches.
struct Alias {
    module: usize,
    index: ControlIndex,
    /// Its own kind, so a value converts to what it holds; `None` when the
    /// key's value can never be one (a payload).
    kind: Option<DeclKind>,
    /// Its own clamp: an integer that clamps takes any whole number in its
    /// domain ([`integer_domain`](crate::control_request::integer_domain)),
    /// clamping it as it applies.
    clamp: Option<(f32, f32)>,
    /// For a choice reached by a choice: each of the key's options as this
    /// alias numbers it, by name (`None` where it has no such option).
    choices: Box<[Option<u32>]>,
    /// How the key's value lands in it, when its entry declares a
    /// `target_range` (see `entries`).
    map: Option<TargetMap>,
}

impl Alias {
    /// The key's `value` as this alias takes it: mapped into its units when
    /// its entry maps the key, then as its own kind holds it. `None` when
    /// it cannot hold it. Allocation-, free- and lock-free.
    #[inline]
    fn converted(&self, value: RtValue) -> Option<RtValue> {
        let value = match (self.map, value) {
            (Some(map), RtValue::F32(number)) => RtValue::F32(map.forward(number)),
            (Some(map), RtValue::I32(whole)) => RtValue::F32(map.forward(whole as f32)),
            _ => value,
        };
        convert(value, self.kind?, self.clamp, &self.choices)
    }
}

impl DevelopmentControls {
    pub(super) fn declared(&self) -> (&ControlTable, &ControlCells) {
        (&self.table, &self.cells)
    }

    /// The inner controls `control` reaches directly: each declared
    /// alias's module and index.
    #[cfg(debug_assertions)]
    pub(super) fn targets(&self, control: ControlIndex) -> Vec<(usize, ControlIndex)> {
        let exposed = self.exposed.get(usize::from(control.0));
        let aliases = exposed.into_iter().flat_map(|exposed| &exposed.aliases);
        aliases.map(|alias| (alias.module, alias.index)).collect()
    }

    /// Applies `value`, held within the range `control` declares, to every
    /// declared alias of `control` in turn (see [`Alias::converted`]),
    /// publishing each inner control's new value. Returns what the first
    /// alias then holds, or for a mapped key the value it was written,
    /// held. A value an alias cannot hold, or an alias whose module is
    /// gone, is refused before any alias changes; past that, an alias's own
    /// refusal (a module refusing what its declaration takes) is returned,
    /// and every other alias still applies. Audio thread: allocation-,
    /// free- and lock-free as long as the inner modules' `apply` are.
    pub(super) fn apply(
        &self,
        modules: &mut [GraphModule],
        control: ControlIndex,
        value: RtValue,
    ) -> Result<RtValue, Refusal> {
        let exposed = (self.exposed.get(usize::from(control.0))).ok_or(Refusal::Unsupported)?;
        let value = held(value, exposed.range);
        for alias in &exposed.aliases {
            if alias.module >= modules.len() {
                return Err(Refusal::TargetGone);
            }
            if alias.converted(value).is_none() {
                return Err(Refusal::Invalid);
            }
        }
        let mut first = None;
        let mut refused = None;
        for alias in &exposed.aliases {
            let Some(module) = modules.get_mut(alias.module) else {
                refused.get_or_insert(Refusal::TargetGone);
                continue;
            };
            let module = module.module_mut();
            // Its own automation still waiting was written before this.
            take_automation(module);
            let converted = alias.converted(value).ok_or(Refusal::Invalid);
            let result = converted.and_then(|value| {
                apply_declared(module, alias.index, value)?;
                let (_, cells) = module.declared().ok_or(Refusal::Unsupported)?;
                cells.load(alias.index).ok_or(Refusal::Unsupported)
            });
            if let Err(refusal) = result {
                refused.get_or_insert(refusal);
            }
            first.get_or_insert(result);
        }
        match (refused, first) {
            (Some(refusal), _) => Err(refusal),
            (None, Some(_)) if exposed.mapped => Ok(value),
            (None, Some(applied)) => applied,
            (None, None) => Err(Refusal::Unsupported),
        }
    }

    /// Calls `f` with each inner control `control` reaches, and those its
    /// nested developments reach in turn (see
    /// [`crate::Module::for_each_alias`]). Allocation-, free- and
    /// lock-free.
    pub(super) fn for_each_alias(
        &self,
        modules: &[GraphModule],
        control: ControlIndex,
        f: &mut dyn FnMut(&ControlTable, &ControlCells, ControlIndex),
    ) {
        let Some(exposed) = self.exposed.get(usize::from(control.0)) else {
            return;
        };
        for alias in &exposed.aliases {
            let Some(module) = modules.get(alias.module) else {
                continue;
            };
            let module = module.module();
            if let Some((table, cells)) = module.declared() {
                f(table, cells, alias.index);
            }
            module.for_each_alias(alias.index, f);
        }
    }

    /// Where `control` stands through its first alias, to the leaf (see
    /// [`crate::Module::alias_value`]): that alias's pending automation,
    /// else its value. A mapped key reads its own: a write staged on it,
    /// else what it was last written. Audio thread.
    pub(super) fn alias_value(
        &self,
        modules: &[GraphModule],
        control: ControlIndex,
    ) -> Option<RtValue> {
        let exposed = self.exposed.get(usize::from(control.0))?;
        if exposed.mapped {
            return self.cells.current(control);
        }
        let alias = exposed.aliases.first()?;
        let module = modules.get(alias.module)?.module();
        if let Some(value) = module.alias_value(alias.index) {
            return Some(value);
        }
        let (_, cells) = module.declared()?;
        (cells.automation.written(alias.index)).or_else(|| cells.load(alias.index))
    }

    /// Hands `payload` to payload control `control`'s alias, or to each of
    /// its aliases the payload of its own it packs (see `fan_out`),
    /// returning what it replaces, or refuses it and hands it back. Audio
    /// thread, as [`Self::apply`].
    pub(super) fn apply_payload(
        &self,
        modules: &mut [GraphModule],
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        let aliases = match self.exposed.get(usize::from(control.0)) {
            Some(exposed) if !exposed.aliases.is_empty() => &exposed.aliases,
            _ => return Err((Refusal::Unsupported, payload)),
        };
        if aliases.iter().any(|alias| alias.module >= modules.len()) {
            return Err((Refusal::TargetGone, payload));
        }
        let mut apply = |position: usize, payload| {
            let alias: &Alias = &aliases[position];
            let module = modules[alias.module].module_mut();
            // Its own automation still waiting was written before this.
            take_automation(module);
            module.apply_payload(alias.index, payload)
        };
        match aliases.len() {
            1 => apply(0, payload),
            count => apply_fanned_out(count, payload, apply),
        }
    }
}

/// Binds every inner module's declared surface to [`Route::Inner`],
/// applying the controls written while it was built: from here on its
/// module is reached only through the development.
pub(super) fn enclose(
    surfaces: &IndexMap<String, ControlSurfaceInstance>,
    modules: &mut [(String, GraphModule)],
) {
    for (id, module) in modules {
        if let Some(surface) = surfaces.get(id) {
            surface.bind(Route::Inner, module.module_mut());
        }
    }
}
