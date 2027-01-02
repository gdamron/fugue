//! Declaring a development's exposed controls as it is built (see the
//! parent module). Control thread.

use std::borrow::Cow;
use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use indexmap::map::Entry;

use super::*;
use crate::control_request::ControlDecl;
use crate::invention::declared::{Declaration, DeclaredSurface};
use crate::invention::development::alias_values::{reach, takes_all};
use crate::invention::development::entries::{self, entry_map, Entries};
use crate::invention::development::listing::Started;
use crate::invention::development::ranges::{self, Ranges};
use crate::invention::DevelopmentControl;
use crate::Invention;

/// The events a development whose aliases queue them keeps for a block,
/// as many as a sample instrument does.
const EVENT_QUEUE: usize = 256;

/// Refuses an exposed payload `control` reaching more than one inner
/// control.
#[derive(Debug)]
pub(in crate::invention::development) struct SharedPayload {
    pub(in crate::invention::development) control: String,
    /// The inner control it reaches first, when the next is declared too.
    reached: Option<String>,
}

impl fmt::Display for SharedPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { control, reached } = self;
        write!(
            f,
            "Development control '{control}': a payload control reaches exactly one inner control"
        )?;
        match reached {
            Some(first) => write!(f, ", and '{control}' already reaches '{first}'"),
            None => Ok(()),
        }
    }
}

impl Error for SharedPayload {}

/// One exposed key as its aliases are found.
struct Key {
    decl: ControlDecl,
    /// The value it starts at.
    start: RtValue,
    exposed: Exposed,
    /// Its first declared alias, for the build error.
    first: String,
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
    pub(in crate::invention::development) fn new(
        development: &str,
        definition: &Invention,
        surfaces: &IndexMap<String, ControlSurfaceInstance>,
        module_indexes: &HashMap<String, usize>,
        started: &Started,
    ) -> Result<Option<(Self, DeclaredSurface)>, Box<dyn Error>> {
        let ranges = Ranges::of(development, definition);
        let named = Entries::of(development, definition);
        named.check()?;
        let mut keys: IndexMap<&str, Key> = IndexMap::new();
        // Whether an event alias's module plays every event written.
        let mut queued = false;
        for control in &definition.controls {
            let range = ranges.get(&control.name)?;
            let map = entry_map(development, control, range)?;
            let declaration = surfaces
                .get(&control.module)
                .and_then(|surface| surface.declaration(&control.control));
            check_entry(development, control, (range, map), declaration.as_ref())?;
            let Some(found) = declaration else {
                continue;
            };
            let module = *module_indexes
                .get(&control.module)
                .ok_or_else(|| format!("Unknown control module: {}", control.module))?;
            queued |= found.decl.event && found.queued;
            let key = match keys.entry(&control.name) {
                Entry::Occupied(key) => key.into_mut(),
                Entry::Vacant(new) => {
                    new.insert(Key::new(control, &found, (range, map), &named, started))
                }
            };
            key.add_alias(control, module, &found, map)?;
        }
        if keys.is_empty() {
            return Ok(None);
        }
        // Nor may an undeclared alias share a payload key.
        for (name, key) in &keys {
            let entries = (definition.controls.iter()).filter(|control| control.name == *name);
            if key.decl.kind == DeclKind::Payload && entries.count() > key.exposed.aliases.len() {
                return Err(Box::new(SharedPayload {
                    control: name.to_string(),
                    reached: None,
                }));
            }
        }
        let mut decls = Vec::with_capacity(keys.len());
        let mut starts = Vec::with_capacity(keys.len());
        let mut exposed = Vec::with_capacity(keys.len());
        for key in keys.into_values() {
            decls.push(key.decl);
            starts.push(key.start);
            exposed.push(key.exposed);
        }
        let table =
            ControlTable::built(decls).map_err(|why| format!("Development controls: {why}"))?;
        // So does the development, so a chord through it plays whole.
        let cells = Arc::new(match queued {
            true => ControlCells::queuing_events(starts, EVENT_QUEUE, None),
            false => ControlCells::new(starts),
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
            exposed: exposed.into(),
        };
        Ok(Some((controls, surface)))
    }
}

/// Refuses a `range` or `map` that entry `control` of `development`
/// declares and its inner control, declared as `found`, cannot take.
fn check_entry(
    development: &str,
    control: &DevelopmentControl,
    (range, map): (Option<(f32, f32)>, Option<TargetMap>),
    found: Option<&Declaration>,
) -> Result<(), String> {
    let name = &control.name;
    let alias = format!("{}.{}", control.module, control.control);
    let entry = entries::named(development, name, &alias);
    match (control.target_range.filter(|_| map.is_some()), range, found) {
        (Some(target), _, Some(found)) => {
            let ends = entries::target_ends(&entry, target)?;
            entries::check_target(&entry, &alias, ends, &found.decl)
        }
        (Some(_), _, None) => Err(entries::undeclared(&entry, &alias)),
        (None, Some(range), Some(found)) => ranges::check(
            &ranges::named(development, name),
            range,
            &alias,
            &found.decl,
        ),
        (None, Some(range), None) => {
            let named = ranges::named(development, name);
            Err(ranges::undeclared(&named, range, &alias))
        }
        (None, None, _) => Ok(()),
    }
}

impl Key {
    /// The key `control` names, declared from its first declared alias,
    /// `found`, which [`Self::add_alias`] has yet to add.
    fn new(
        control: &DevelopmentControl,
        found: &Declaration,
        (range, map): (Option<(f32, f32)>, Option<TargetMap>),
        named: &Entries,
        started: &Started,
    ) -> Self {
        let mut decl = ControlDecl {
            key: Cow::Owned(control.name.clone()),
            indexed: false,
            count: 1,
            // A declared range is the key's own, which it holds writes
            // within (only a number declares one, see `ranges::check`).
            kind: match range {
                Some((min, max)) => DeclKind::Number { min, max },
                None => found.decl.kind,
            },
            // Each alias clamps for itself as it applies; an integer keeps
            // its clamp, so the key takes every whole number its first
            // alias does. A key declaring a range clamps to it first.
            clamp: match found.decl.kind {
                _ if range.is_some() => range,
                DeclKind::Integer { .. } => found.decl.clamp,
                _ => None,
            },
            // Its declared default, mapped back from its first alias's and
            // held within its range.
            default: in_key_terms(found.decl.default, map, range),
            // A key lists itself, whatever count its alias's module lists
            // it below.
            listed_below: None,
            // A part's whole is the inner module's, which the inner surface
            // builds as the write reaches it.
            part: None,
            // Its label is the inner control's only under the same,
            // unindexed key; a key the development names itself is tidied
            // from that name. An indexed inner control's label is dropped
            // too: the declaration holds only its unindexed form ("Send",
            // not "Send 2"), which the exposed surface lists formatted.
            label: (found.decl.label)
                .filter(|_| control.name == control.control && !found.decl.indexed),
            ..found.decl.clone()
        };
        // A key mapped by its first entry is in other units than that
        // alias: it shows none of its hints (see `listing`).
        if (named.get(&control.name)).is_some_and(|name| name.first_mapped) {
            decl.description = Cow::Borrowed("");
            decl.unit = "";
            (decl.scale, decl.step, decl.precision, decl.format) = (None, None, None, None);
        }
        let mapped = named.mapped(&control.name);
        let start = match mapped {
            true => (started.exposed(&control.name))
                .map_or_else(|| in_key_terms(found.current, map, range), RtValue::F32),
            false => found.current,
        };
        Self {
            decl,
            start,
            exposed: Exposed {
                aliases: Vec::new(),
                range,
                mapped,
            },
            first: format!("{}.{}", control.module, control.control),
        }
    }

    /// Adds the alias entry `control` gives the key: the control declared
    /// as `found` of inner module `module`. Refuses one that cannot take
    /// every value the first does.
    fn add_alias(
        &mut self,
        control: &DevelopmentControl,
        module: usize,
        found: &Declaration,
        map: Option<TargetMap>,
    ) -> Result<(), Box<dyn Error>> {
        let first = &self.decl;
        let payload = first.kind == DeclKind::Payload || found.decl.kind == DeclKind::Payload;
        // Each alias builds its own payload (a sample), or refuses every
        // live write as one read only at build does.
        let fans_out = (first.loads_on_write && found.decl.loads_on_write)
            || (first.read_at_build && found.decl.read_at_build);
        if payload && !fans_out && !self.exposed.aliases.is_empty() {
            return Err(Box::new(SharedPayload {
                control: control.name.clone(),
                reached: Some(self.first.clone()),
            }));
        }
        // What a control's own reader makes of a value (a press, a kit's
        // slot) means nothing to one read another way, whatever number
        // holds it.
        if found.decl.reader != first.reader {
            return Err(format!(
                "Development control '{}': '{}' and '{}.{}' read what is written to them \
                 differently, so they cannot share a name; give each its own",
                control.name, self.first, control.module, control.control
            )
            .into());
        }
        if found.decl.writer != first.writer || !takes_all(first, &found.decl) {
            return Err(format!(
                "Development control '{}': '{}.{}' does not take every value '{}' does; \
                 the aliases of one key must, with the one taking the fewest listed first",
                control.name, control.module, control.control, self.first
            )
            .into());
        }
        let (kind, choices) = reach(first.kind, found.decl.kind);
        // One event alias makes the key an event: never coalesced.
        self.decl.event |= found.decl.event;
        // And one reserved alias (a note off) makes it reserved, so a live
        // write to it takes the room kept for one.
        self.decl.reserved |= found.decl.reserved;
        self.decl.only_while_playing |= found.decl.only_while_playing;
        // And one reaching a script or an agent makes it drive one.
        self.decl.host |= found.decl.host;
        self.exposed.aliases.push(Alias {
            module,
            index: found.index,
            kind,
            clamp: found.decl.clamp,
            choices,
            map,
        });
        Ok(())
    }
}

/// `value`, what a key's first alias holds, as the key holds it: mapped
/// back through that alias's map, when it has one, and held within the
/// key's range.
fn in_key_terms(value: RtValue, map: Option<TargetMap>, range: Option<(f32, f32)>) -> RtValue {
    let value = match (map, value) {
        (Some(map), RtValue::F32(number)) => RtValue::F32(map.inverse(number)),
        (_, value) => value,
    };
    held(value, range)
}
