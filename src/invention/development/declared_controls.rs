//! A development's exposed controls that reach declared inner controls.
//!
//! An exposed key aliases one or more inner controls (an explicit fan-out:
//! one `decay` reaching every voice). When any of them is declared, the key
//! is declared on the development too, with that first declared alias's
//! kind: a write to it is one request for the development, applied on the
//! audio thread by fanning out to every declared alias. Undeclared aliases
//! (host state, such as an agent's prompt) are written by the
//! development's surface directly. The inner declared surfaces are bound to [`Route::Inner`]: their
//! modules are reached only through the development.
//!
//! A declaration states exactly what its module accepts, and a development
//! is no exception: every later declared alias of a key must take every
//! value its first one does ([`takes_all`]), or the development fails to
//! build. So the alias taking the fewest values is listed first (a choice
//! with the fewest options, the narrowest integer range).
//!
//! A payload key reaches exactly one inner payload control: its payload is
//! handed on whole, and the one value it replaces is retired. A payload
//! that loads what its value names (`loads_on_write`, a sample file) is the
//! exception: it may reach several, each built and retired on its own (see
//! `fan_out`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use indexmap::IndexMap;

use crate::control_request::{
    apply_declared, take_automation, ControlCells, ControlDecl, ControlIndex, ControlTable,
    DeclKind, Refusal, RtValue, TargetMap,
};
use crate::invention::declared::{DeclaredSurface, Route};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::payload::{Payload, Retired};

use super::alias_values::{convert, reach, takes_all};
use super::entries::{self, entry_map, Entries};
use super::fan_out::apply_fanned_out;
use super::listing::Started;
use super::ranges::{self, Ranges};
use crate::{GraphModule, Invention};

mod seed;
mod voice_alias;

/// The events a development whose aliases queue them keeps for a block,
/// as many as a sample instrument does.
const EVENT_QUEUE: usize = 256;

/// The declared aliases behind each of a development's declared controls.
pub(super) struct DevelopmentControls {
    table: ControlTable,
    cells: Arc<ControlCells>,
    /// Per declared control, in table order: each declared alias.
    aliases: Vec<Vec<Alias>>,
    /// Per declared control, in table order: the range it declares (see
    /// `ranges`), which it holds each write within before its aliases
    /// take it.
    ranges: Vec<Option<(f32, f32)>>,
    /// Per declared control, in table order: whether an alias maps it (see
    /// `entries`), so it keeps its own value in its cell rather than read
    /// it from its first alias.
    mapped: Vec<bool>,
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
    /// The key's `value` as this alias is handed it: mapped into its units
    /// when its entry maps the key.
    #[inline]
    fn handed(&self, value: RtValue) -> RtValue {
        match (self.map, value) {
            (Some(map), RtValue::F32(number)) => RtValue::F32(map.forward(number)),
            (Some(map), RtValue::I32(whole)) => RtValue::F32(map.forward(whole as f32)),
            _ => value,
        }
    }
}

impl DevelopmentControls {
    /// Declares every exposed key with a declared alias, or `None` when no
    /// alias is declared. Also returns the development surface's declared
    /// part, sharing the cells. Fails when a later declared alias of a key
    /// would refuse a value its first takes (see the module docs), a
    /// key's declared range does not narrow every unmapped alias (see
    /// `ranges`), or an entry's map cannot work (see `entries`). A mapped
    /// key starts at the value `started` gives it, else where its first
    /// alias's map puts that alias's start.
    pub(super) fn new(
        development: &str,
        definition: &Invention,
        surfaces: &IndexMap<String, ControlSurfaceInstance>,
        module_indexes: &HashMap<String, usize>,
        started: &Started,
    ) -> Result<Option<(Self, DeclaredSurface)>, String> {
        let mut decls: Vec<ControlDecl> = Vec::new();
        let mut current = Vec::new();
        let mut aliases: Vec<Vec<Alias>> = Vec::new();
        let mut ranges: Vec<Option<(f32, f32)>> = Vec::new();
        let mut mapped = Vec::new();
        let declared = Ranges::of(development, definition);
        let named = Entries::of(development, definition);
        named.check()?;
        // Where each key's declaration sits in `decls`.
        let mut positions: HashMap<&str, usize> = HashMap::new();
        // Each key's first declared alias, for the build error.
        let mut firsts: Vec<String> = Vec::new();
        // Whether an event alias's module plays every event written.
        let mut queued = false;
        for control in &definition.controls {
            let range = declared.get(&control.name)?;
            let map = entry_map(development, control, range)?;
            let alias = format!("{}.{}", control.module, control.control);
            let Some(found) = surfaces
                .get(&control.module)
                .and_then(|surface| surface.declaration(&control.control))
            else {
                if map.is_some() {
                    return Err(entries::undeclared(development, &control.name, &alias));
                }
                if let Some(range) = range {
                    return Err(ranges::undeclared(
                        development,
                        &control.name,
                        range,
                        &alias,
                    ));
                }
                continue;
            };
            match (map, range) {
                (Some(_), _) => {
                    entries::check_target(development, &control.name, &alias, control, &found.decl)?
                }
                (None, Some(range)) => {
                    ranges::check(development, &control.name, range, &alias, &found.decl)?
                }
                (None, None) => {}
            }
            let module = *module_indexes
                .get(&control.module)
                .ok_or_else(|| format!("Unknown control module: {}", control.module))?;
            let position = match positions.get(control.name.as_str()) {
                Some(&position) => position,
                None => {
                    decls.push(ControlDecl {
                        key: Cow::Owned(control.name.clone()),
                        indexed: false,
                        count: 1,
                        // A declared range is the key's own, which it
                        // holds writes within (only a number declares
                        // one, see `ranges::check`).
                        kind: match range {
                            Some((min, max)) => DeclKind::Number { min, max },
                            None => found.decl.kind,
                        },
                        // Each alias clamps for itself as it applies; an
                        // integer keeps its clamp, so the key takes every
                        // whole number its first alias does. A key
                        // declaring a range clamps to it first.
                        clamp: match found.decl.kind {
                            _ if range.is_some() => range,
                            DeclKind::Integer { .. } => found.decl.clamp,
                            _ => None,
                        },
                        // Its declared default, mapped back from its first
                        // alias's and held within its range.
                        default: exposed(found.decl.default, map, range),
                        // A key lists itself, whatever count its alias's
                        // module lists it below.
                        listed_below: None,
                        // A part's whole is the inner module's, which the
                        // inner surface builds as the write reaches it.
                        part: None,
                        // Its label is the inner control's only under the
                        // same, unindexed key; a key the development names
                        // itself is tidied from that name. An indexed inner
                        // control's label is dropped too: the declaration
                        // holds only its unindexed form ("Send", not "Send 2"),
                        // which the exposed surface lists formatted.
                        label: found
                            .decl
                            .label
                            .filter(|_| control.name == control.control && !found.decl.indexed),
                        ..found.decl.clone()
                    });
                    // A key mapped by its first entry is in other units than
                    // that alias: it shows none of its hints (see `listing`).
                    if named
                        .get(&control.name)
                        .is_some_and(|name| name.first_mapped)
                    {
                        let decl = decls.last_mut().expect("just declared");
                        decl.description = Cow::Borrowed("");
                        decl.unit = "";
                        (decl.scale, decl.step, decl.precision, decl.format) =
                            (None, None, None, None);
                    }
                    current.push(match named.mapped(&control.name) {
                        true => (started.exposed.iter())
                            .find(|(name, _)| *name == control.name)
                            .map(|(_, start)| RtValue::F32(*start))
                            .unwrap_or_else(|| exposed(found.current, map, range)),
                        false => found.current,
                    });
                    mapped.push(named.mapped(&control.name));
                    aliases.push(Vec::new());
                    ranges.push(range);
                    firsts.push(format!("{}.{}", control.module, control.control));
                    positions.insert(&control.name, decls.len() - 1);
                    decls.len() - 1
                }
            };
            let first = &decls[position];
            let payload = first.kind == DeclKind::Payload || found.decl.kind == DeclKind::Payload;
            // Each alias builds its own payload (a sample), or refuses every
            // live write as one read only at build does.
            let fans_out = (first.loads_on_write && found.decl.loads_on_write)
                || (first.read_at_build && found.decl.read_at_build);
            if payload && !fans_out && !aliases[position].is_empty() {
                return Err(format!(
                    "Development control '{}': a payload control reaches exactly one \
                     inner control, and '{}' already reaches '{}'",
                    control.name, control.name, firsts[position]
                ));
            }
            if found.decl.writer != first.writer || !takes_all(first, &found.decl) {
                return Err(format!(
                    "Development control '{}': '{}.{}' does not take every value '{}' does; \
                     the aliases of one key must, with the one taking the fewest listed first",
                    control.name, control.module, control.control, firsts[position]
                ));
            }
            // One event alias makes the key an event: never coalesced.
            decls[position].event |= found.decl.event;
            // And one reserved alias (a note off) makes it reserved, so a
            // live write to it takes the room kept for one.
            decls[position].reserved |= found.decl.reserved;
            queued |= found.decl.event && found.queued;
            let (kind, choices) = reach(decls[position].kind, found.decl.kind);
            aliases[position].push(Alias {
                module,
                index: found.index,
                kind,
                clamp: found.decl.clamp,
                choices,
                map,
            });
        }
        if decls.is_empty() {
            return Ok(None);
        }
        // Nor may an undeclared alias share a payload key.
        let payloads =
            (decls.iter().zip(&aliases)).filter(|(decl, _)| decl.kind == DeclKind::Payload);
        for (decl, declared) in payloads {
            let listed = definition.controls.iter();
            if listed.filter(|control| control.name == decl.key).count() > declared.len() {
                return Err(format!(
                    "Development control '{}': a payload control reaches exactly one \
                     inner control",
                    decl.key
                ));
            }
        }
        let table =
            ControlTable::built(decls).map_err(|why| format!("Development controls: {why}"))?;
        // So does the development, so a chord through it plays whole.
        let cells = Arc::new(match queued {
            true => ControlCells::queuing_events(current, EVENT_QUEUE, None),
            false => ControlCells::new(current),
        });
        let surface = DeclaredSurface::fanning_out(table.clone(), cells.clone());
        // A payload key reads back as its one alias does, until written.
        for control in &definition.controls {
            if surface.is_payload(&control.name) {
                let inner = surfaces.get(&control.module);
                if let Some(Ok(shown)) = inner.map(|inner| inner.get_control(&control.control)) {
                    surface.show_payload(&control.name, shown);
                }
            }
        }
        let controls = Self {
            table,
            cells,
            aliases,
            ranges,
            mapped,
        };
        Ok(Some((controls, surface)))
    }

    pub(super) fn declared(&self) -> (&ControlTable, &ControlCells) {
        (&self.table, &self.cells)
    }

    /// The inner controls `control` reaches directly: each declared
    /// alias's module and index.
    #[cfg(debug_assertions)]
    pub(super) fn targets(&self, control: ControlIndex) -> Vec<(usize, ControlIndex)> {
        let aliases = self.aliases.get(usize::from(control.0));
        let aliases = aliases.into_iter().flatten();
        aliases.map(|alias| (alias.module, alias.index)).collect()
    }

    /// Applies `value`, held within the range `control` declares, to every
    /// declared alias of `control` in turn, each as its own kind holds it,
    /// each mapped into its units when its entry maps the key, publishing
    /// each inner control's new value. Returns what the first alias then
    /// holds, or for a mapped key the value it was written, held. A value an alias cannot
    /// hold, or an alias whose module is gone, is refused before any alias
    /// changes; past that, an alias's own refusal (a module refusing what
    /// its declaration takes) is returned, and every other alias still
    /// applies. Audio thread: allocation-, free- and lock-free as long as
    /// the inner modules' `apply` are.
    pub(super) fn apply(
        &self,
        modules: &mut [GraphModule],
        control: ControlIndex,
        value: RtValue,
    ) -> Result<RtValue, Refusal> {
        let aliases = self
            .aliases
            .get(usize::from(control.0))
            .ok_or(Refusal::Unsupported)?;
        let value = match (self.ranges.get(usize::from(control.0)), value) {
            (Some(Some((min, max))), RtValue::F32(number)) => {
                RtValue::F32(number.max(*min).min(*max))
            }
            _ => value,
        };
        for alias in aliases {
            if alias.module >= modules.len() {
                return Err(Refusal::TargetGone);
            }
            if alias
                .kind
                .and_then(|kind| convert(alias.handed(value), kind, alias.clamp, &alias.choices))
                .is_none()
            {
                return Err(Refusal::Invalid);
            }
        }
        let mut first = None;
        let mut refused = None;
        for alias in aliases {
            let Some(module) = modules.get_mut(alias.module) else {
                refused.get_or_insert(Refusal::TargetGone);
                continue;
            };
            let module = module.module_mut();
            // Its own automation still waiting was written before this.
            take_automation(module);
            let converted = alias
                .kind
                .and_then(|kind| convert(alias.handed(value), kind, alias.clamp, &alias.choices));
            let result = converted.ok_or(Refusal::Invalid).and_then(|value| {
                apply_declared(module, alias.index, value)?;
                let (_, cells) = module.declared().ok_or(Refusal::Unsupported)?;
                cells.load(alias.index).ok_or(Refusal::Unsupported)
            });
            if let Err(refusal) = result {
                refused.get_or_insert(refusal);
            }
            first.get_or_insert(result);
        }
        let mapped = self.mapped.get(usize::from(control.0)) == Some(&true);
        match (refused, first) {
            (Some(refusal), _) => Err(refusal),
            (None, Some(_)) if mapped => Ok(value),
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
        let Some(aliases) = self.aliases.get(usize::from(control.0)) else {
            return;
        };
        for alias in aliases {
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
        if self.mapped.get(usize::from(control.0)) == Some(&true) {
            return self.cells.current(control);
        }
        let alias = self.aliases.get(usize::from(control.0))?.first()?;
        let module = modules.get(alias.module)?.module();
        if let Some(value) = module.alias_value(alias.index) {
            return Some(value);
        }
        let (_, cells) = module.declared()?;
        (cells.automation.written(alias.index)).or_else(|| cells.load(alias.index))
    }
}

impl DevelopmentControls {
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
        let aliases = match self.aliases.get(usize::from(control.0)) {
            Some(aliases) if !aliases.is_empty() => aliases,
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

/// `value`, what a key's first alias holds, as the key holds it: mapped
/// back through that alias's map, when it has one, and held within the
/// key's range.
fn exposed(value: RtValue, map: Option<TargetMap>, range: Option<(f32, f32)>) -> RtValue {
    let value = match (map, value) {
        (Some(map), RtValue::F32(number)) => RtValue::F32(map.inverse(number)),
        (_, value) => value,
    };
    match (range, value) {
        (Some((min, max)), RtValue::F32(number)) => RtValue::F32(number.max(min).min(max)),
        (_, value) => value,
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
