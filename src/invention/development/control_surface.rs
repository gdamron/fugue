//! The control surface a development shows the document around it: each
//! exposed name read, checked and written through the inner controls its
//! entries reach. Its declared part, written as requests the audio thread
//! applies, is in `declared_controls`.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use indexmap::IndexMap;

use super::entries::{entry_map, Entries};
use super::listing::{check_display, listing, Started};
use super::ranges::Ranges;
use super::retarget::InnerOrder;
use crate::audio_thread::ControlLock;
use crate::control_request::{Automation, RtValue, TargetMap};
use crate::invention::declared::{Declaration, DeclaredSurface, Queued, Route, WriteOptions};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::modules::control_scheduler::SurfaceDirectory;
use crate::payload::Payload;
use crate::{ControlMeta, ControlSurface, ControlValue, Invention, Module};

/// One entry of an exposed name: the inner control it reaches.
pub(super) struct AliasedControl {
    /// What the name would list by this entry; only its first entry's is
    /// shown.
    pub(super) meta: ControlMeta,
    pub(super) module_id: String,
    pub(super) key: String,
    /// How the name's value lands in this entry's control, when the entry
    /// declares a `target_range` (see `entries`).
    map: Option<TargetMap>,
    /// The range the name's entries declare, which holds every write to it.
    range: Option<(f32, f32)>,
    /// Whether an entry of the name maps it: the name then keeps its own
    /// value, which no inner control holds.
    mapped: bool,
}

impl AliasedControl {
    /// What this entry is handed of `value`, a value of its name: held
    /// within the name's range and mapped when the entry maps it, else
    /// `value` as is.
    fn handed(&self, value: ControlValue) -> ControlValue {
        match (self.map, self.range, &value) {
            (Some(map), Some((min, max)), ControlValue::Number(number)) => {
                ControlValue::Number(map.forward(number.max(min).min(max)))
            }
            _ => value,
        }
    }

    /// Whether this entry maps the value it is handed.
    pub(super) fn maps(&self) -> bool {
        self.map.is_some()
    }
}

/// The control surface a development exposes to its outer document.
///
/// The development's internal runtime is consumed when the development is
/// built, but its control-surface directory is kept here for the
/// development's lifetime: an inner `control_scheduler` holds only a weak
/// reference to it, and resolves every new `schedule` through it.
///
/// `surfaces` is a copy of that directory's contents, used for every lookup,
/// so reads and writes never lock the directory. Both are made on control
/// threads: an outer scheduler finds an exposed control here once, then plays
/// it through the inner controls' own automation. The two change only
/// together, on a control thread while no one else holds the surface, as an
/// instance is prepared to take another over (see `carry`), and are fixed
/// from then on. Validation and the inner setters therefore resolve against
/// the same directory.
pub(super) struct DevelopmentControlSurface {
    pub(super) controls: Vec<AliasedControl>,
    pub(super) surfaces: IndexMap<String, ControlSurfaceInstance>,
    /// Kept alive here for inner schedulers, and never locked once the
    /// surface is shared.
    pub(super) directory: SurfaceDirectory,
    /// The exposed controls reaching declared inner controls (see
    /// `declared_controls`): written as the development's own requests.
    pub(super) declared: Option<DeclaredSurface>,
    /// What a payload's inner order is computed from (see `retarget`).
    pub(super) order: InnerOrder,
    /// Whether its declared part and every inner control it aliases are
    /// checked alike on any instance built alike (see
    /// [`ControlSurface::rules_fixed_at_build`]): its own listing is fixed
    /// at build, so then its whole surface is.
    rules_fixed: bool,
    /// The names whose entries reach inner modules built alike, when its
    /// rules are fixed at build: the first entry checks a write for all
    /// (see `alike`).
    pub(super) alike: HashSet<String>,
    /// The entries of each name, as indexes in `controls`, in the order the
    /// names first appear: the order it lists them in.
    names: IndexMap<String, Vec<usize>>,
    /// Whether any name it lists is a payload of its declared part: only
    /// then can a write show through another name (see `set_undeclared`).
    payloads: bool,
    /// Held by a declared key's write from its ranking through its
    /// delivery: so a write that loses offline almost always loses before
    /// it records or writes anything (see `DeclaredSurface::admits`), and
    /// the order each payload write carries counts every write before it.
    writing: ControlLock<()>,
    /// Set when `voice_count` built it (see `carry`).
    pub(super) voiced: Option<super::carry::Voiced>,
    /// What an edit rebuilding the instance compares its own inner modules
    /// with, set as the factory builds it (see `carry`).
    pub(super) shape: Option<super::carry::Shape>,
    /// Set on the surface of an instance built to keep another's inner
    /// modules, while it has yet to take them over (see `carry`): until
    /// then the modules it reads through hold the values written to them,
    /// and its declared values are read from its own cells, the
    /// document's.
    pub(super) keeping: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl DevelopmentControlSurface {
    /// Builds the surface over `directory`, the development's internal
    /// runtime directory, retaining it (see the type docs).
    pub(super) fn new(
        name: &str,
        definition: &Invention,
        directory: SurfaceDirectory,
        declared: Option<DeclaredSurface>,
        order: InnerOrder,
        started: &Started,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let surfaces = directory.lock().unwrap().clone();
        let mut controls: Vec<AliasedControl> = Vec::with_capacity(definition.controls.len());
        let mut names: IndexMap<String, Vec<usize>> = IndexMap::new();
        let ranges = Ranges::of(name, definition);
        let named = Entries::of(name, definition);
        named.check()?;

        for control in &definition.controls {
            let surface = surfaces
                .get(&control.module)
                .ok_or_else(|| format!("Unknown control module: {}", control.module))?;
            let source = surface
                .controls()
                .into_iter()
                .find(|meta| meta.key == control.control)
                .ok_or_else(|| {
                    format!(
                        "Unknown control '{}' on module '{}'",
                        control.control, control.module
                    )
                })?;

            let range = ranges.get(&control.name)?;
            let map = entry_map(name, control, range)?;
            let payload = (declared.as_ref()).is_some_and(|d| d.is_payload(&control.name));
            let meta = listing(control, source, (range, map), &named, payload, started);
            (names.entry(control.name.clone()).or_default()).push(controls.len());
            controls.push(AliasedControl {
                meta,
                module_id: control.module.clone(),
                key: control.control.clone(),
                map,
                range,
                mapped: named.mapped(&control.name),
            });
        }
        // Each entry with what its name lists: its first entry's listing.
        let listed: Vec<_> = (definition.controls.iter())
            .map(|control| (control, &controls[names[&control.name][0]].meta))
            .collect();
        check_display(name, &listed)?;
        let aliased_fixed = (controls.iter()).all(|control| {
            let inner = surfaces.get(&control.module_id);
            inner.is_some_and(|surface| surface.rules_fixed_at_build())
        });
        let rules_fixed =
            aliased_fixed && (declared.as_ref()).is_none_or(ControlSurface::rules_fixed_at_build);
        let alike = match rules_fixed {
            true => super::alike::alike_names(definition, &controls),
            false => HashSet::new(),
        };
        let payloads = (declared.as_ref())
            .is_some_and(|declared| names.keys().any(|name| declared.is_payload(name)));

        Ok(Self {
            controls,
            surfaces,
            directory,
            declared,
            order,
            rules_fixed,
            alike,
            names,
            payloads,
            writing: ControlLock::new(()),
            voiced: None,
            shape: None,
            keeping: None,
        })
    }

    /// The entries of `key`, in the definition's order.
    fn entries(&self, key: &str) -> impl Iterator<Item = &AliasedControl> {
        let entries = self.names.get(key).into_iter().flatten();
        entries.map(|&at| &self.controls[at])
    }

    /// The first entry of `key`, which its listing and its value are read
    /// from.
    fn first(&self, key: &str) -> Result<&AliasedControl, String> {
        (self.entries(key).next()).ok_or_else(|| format!("Unknown control: {key}"))
    }

    /// The surface of the inner module `entry` reaches.
    fn inner(&self, entry: &AliasedControl) -> Result<&ControlSurfaceInstance, String> {
        (self.surfaces.get(&entry.module_id))
            .ok_or_else(|| format!("Unknown control module: {}", entry.module_id))
    }

    /// Whether an entry of `key` maps it (see `entries`).
    fn mapped(&self, key: &str) -> bool {
        self.entries(key).next().is_some_and(|entry| entry.mapped)
    }

    /// The range the piece narrows `key` of this instance to.
    fn narrowed(&self, key: &str) -> Option<(f32, f32)> {
        self.declared.as_ref()?.narrowed(key)
    }

    /// The declared part, when `key` is one of its controls.
    pub(super) fn declared(&self, key: &str) -> Option<&DeclaredSurface> {
        let declared = self.declared.as_ref()?;
        declared.declares(key).then_some(declared)
    }

    /// The entries of `key` a write's check reads: the first alone when
    /// they reach modules built alike, every one otherwise.
    fn checked(&self, key: &str) -> impl Iterator<Item = &AliasedControl> {
        self.entries(key).take(match self.alike.contains(key) {
            true => 1,
            false => usize::MAX,
        })
    }

    /// Each control `key` aliases, with its module's surface.
    pub(super) fn aliases(
        &self,
        key: &str,
    ) -> impl Iterator<Item = (&AliasedControl, &ControlSurfaceInstance)> {
        (self.entries(key)).filter_map(|control| Some((control, self.inner(control).ok()?)))
    }
}

impl ControlSurface for DevelopmentControlSurface {
    fn controls(&self) -> Vec<ControlMeta> {
        // A key may alias several internal controls (an explicit fan-out);
        // list it once.
        (self.names.values())
            .map(|entries| {
                let mut meta = self.controls[entries[0]].meta.clone();
                // Each key lists the value it holds now, as a module's own
                // surface does, a payload key what it was last written as;
                // an event holds none.
                if !meta.event {
                    if let Ok(now) = self.get_control(&meta.key) {
                        meta.default = now;
                    }
                }
                if let Some(range) = self.narrowed(&meta.key) {
                    meta.narrow(range);
                }
                meta
            })
            .collect()
    }

    /// Coerced by the kind its first entry lists, as the default does by
    /// the listing of [`Self::controls`], without building the listing
    /// (which would cost every key a write of its own).
    fn coerce_value(&self, key: &str, value: ControlValue) -> ControlValue {
        if crate::traits::exact_number::keeps_text(&value) && self.is_whole(key) {
            return value;
        }
        match self.first(key) {
            Ok(entry) => value.coerced_to(&entry.meta.kind),
            Err(_) => value,
        }
    }

    fn get_control(&self, key: &str) -> Result<ControlValue, String> {
        // Until the development runs, a declared control's writes wait in
        // its own cells; after, its first alias holds what was applied.
        // A payload key is read back from what it was last written as.
        // A mapped key reads its own value, which no alias holds.
        let keeping = (self.keeping.as_ref()).is_some_and(|k| k.load(Ordering::Acquire));
        if let Some(declared) = self.declared(key) {
            if declared.is_building() || keeping || declared.is_payload(key) || self.mapped(key) {
                return declared.get_control(key);
            }
        }
        let control = self.first(key)?;
        self.inner(control)?.get_control(&control.key)
    }

    fn set_control(&self, key: &str, value: ControlValue) -> Result<(), String> {
        self.submit(key, value, &WriteOptions::default()).map(drop)
    }

    #[allow(private_interfaces)]
    fn submit(
        &self,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
    ) -> Result<Queued, String> {
        // A key may fan out to several inner controls. One reaching
        // undeclared aliases alone is written through their setters, which
        // check what they take. Any other is one request for the
        // development, checked against every alias first, so a value one of
        // them cannot hold changes none of them.
        if let Some(declared) = self.declared(key) {
            self.validate_control(key, &value, &self.surfaces)?;
            // Held until the write is delivered, so its ranking stands
            // against every other front door. Only a request log's replay
            // can still take the control in between, and a write it
            // overtakes loses as it is applied.
            let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
            // Offline, a write that loses to a higher-ranked one at this
            // sample loses before it records or writes anything.
            if !declared.admits(key, options) {
                return Ok(Queued {
                    lost: true,
                    ..Queued::default()
                });
            }
            // A payload only its alias's own surface can build (a
            // scheduler's resolved schedule) is built there and handed on.
            if declared.is_payload(key) {
                return self.write_payload(declared, (key, value), options);
            }
            // The declared part goes first: its delivery can still fail (a
            // full request queue, a module being installed) or lose, and a
            // write not applied must leave the undeclared aliases as they
            // were.
            let queued = declared.submit(key, value.clone(), options)?;
            // The undeclared aliases (host state such as an agent's prompt)
            // take the value as the write is made, not as its declared
            // part applies: a live write that later loses on the audio
            // thread leaves them holding it.
            if !queued.lost {
                self.set_undeclared(key, value)?;
            }
            return Ok(queued);
        }
        self.set_undeclared(key, value).map(|()| Queued::default())
    }

    /// Built by the alias a payload key reaches, when its surface builds
    /// its own payloads, or by each of its aliases, packed (see
    /// `fan_out`), and wrapped with the inner order it leaves (see
    /// `retarget`): each alias records what it was given first.
    #[allow(private_interfaces)]
    fn prepare_payload(
        &self,
        key: &str,
        value: &ControlValue,
    ) -> Option<Result<(Payload, ControlValue), String>> {
        self.prepared_payload(key, value)
    }

    /// Writes `key`'s undeclared aliases, and theirs in a nested
    /// development, on this (control) thread.
    fn set_undeclared(&self, key: &str, value: ControlValue) -> Result<(), String> {
        self.first(key)?;
        for control in self.entries(key) {
            let handed = control.handed(value.clone());
            (self.inner(control)?).set_undeclared(&control.key, handed)?;
        }
        // A payload written through an outer development reads back as
        // written through every key on the same inner control, as its
        // alias does.
        if let Some(declared) = (self.declared.as_ref()).filter(|_| self.payloads) {
            for shared in self.shared_payload_keys(key) {
                declared.show_payload(shared, value.clone());
            }
        }
        Ok(())
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn bind(&self, route: Route, module: &mut dyn Module) {
        if let Some(declared) = &self.declared {
            declared.bind(route, module);
        }
    }

    fn activate(&self, route: Route) {
        if let Some(declared) = &self.declared {
            declared.activate(route);
        }
    }

    fn retire(&self) {
        if let Some(declared) = &self.declared {
            declared.retire();
        }
    }

    fn declares(&self, key: &str) -> bool {
        self.declared(key).is_some()
    }

    fn writes_undeclared(&self, key: &str) -> bool {
        self.aliases(key)
            .any(|(control, surface)| surface.writes_undeclared(&control.key))
    }

    fn follow_declared(&self, key: &str, value: RtValue) -> Result<(), String> {
        let value = self
            .declared(key)
            .and_then(|declared| declared.value_of(key, value));
        match value {
            Some(value) if self.writes_undeclared(key) => self.set_undeclared(key, value),
            _ => Ok(()),
        }
    }

    /// Only for a key every alias of which automation can write: a key
    /// reaching an undeclared alias cannot be scheduled (its setter runs
    /// on a control thread). A write lands in every alias's own slot
    /// (see [`Automation::aliases`]), so keys sharing an inner control
    /// apply in the order they were written, and a ramp starts from what
    /// the first alias holds or is about to, whichever key (or inner
    /// scheduler) moved it.
    fn automation(&self, key: &str) -> Option<Automation> {
        let mut automation = self.declared(key)?.automation(key)?;
        let aliases = (self.entries(key))
            .map(|control| {
                let alias = self.inner(control).ok()?.automation(&control.key)?;
                Some(Automation {
                    map: control.map,
                    ..alias
                })
            })
            .collect::<Option<Vec<_>>>()?;
        automation.event |= aliases.iter().any(|alias| alias.event);
        automation.aliases = Some(aliases.into());
        Some(automation)
    }

    /// Its declared part, to a development nesting this one: the nesting
    /// development reaches it by request, and the rest by
    /// [`ControlSurface::set_undeclared`].
    fn declaration(&self, key: &str) -> Option<Declaration> {
        self.declared(key)?.declaration(key)
    }

    fn narrow(&self, key: &str, range: Option<(f32, f32)>) {
        if let Some(declared) = self.declared(key) {
            declared.narrow(key, range);
        }
    }

    fn make_range_room(&self) {
        if let Some(declared) = &self.declared {
            declared.make_range_room();
        }
    }

    /// The range the piece narrows `key` to, else the one it declares;
    /// without either, the range every inner control it aliases holds, when
    /// they all hold the same one; `None` otherwise, as each alias then
    /// clamps a write for itself.
    fn held_range(&self, key: &str) -> Option<(f32, f32)> {
        let declared = || self.entries(key).next()?.range;
        if let Some(range) = self.narrowed(key).or_else(declared) {
            return Some(range);
        }
        let mut ranges =
            (self.checked(key)).map(|entry| self.inner(entry).ok()?.held_range(&entry.key));
        let first = ranges.next()??;
        ranges.all(|range| range == Some(first)).then_some(first)
    }

    fn rules_fixed_at_build(&self) -> bool {
        self.rules_fixed
    }

    fn refuses_writes(&self, key: &str) -> bool {
        let first = self.first(key);
        first.is_ok_and(|control| {
            (self.inner(control)).is_ok_and(|surface| surface.refuses_writes(&control.key))
        })
    }

    /// Validates the write against every internal control `key` aliases.
    /// Inner surfaces resolve against the development's own directory, as
    /// their setters do, never against the outer candidate's.
    fn validate_control(
        &self,
        key: &str,
        value: &ControlValue,
        _surfaces: &crate::traits::ControlSurfaceMap,
    ) -> Result<(), String> {
        self.first(key)?;
        for control in self.checked(key) {
            // A mapped entry is asked about the value it would be handed.
            let handed = control.handed(value.clone());
            (self.inner(control)?).validate_control(&control.key, &handed, &self.surfaces)?;
        }
        Ok(())
    }
}
