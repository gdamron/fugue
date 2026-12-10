use super::*;
use crate::control_request::{Automation, RtValue, TargetMap};
use crate::invention::declared::{Declaration, DeclaredSurface, Queued, Route, WriteOptions};
use crate::modules::control_scheduler::SurfaceDirectory;
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::PoisonError;

use super::entries::{entry_map, Entries};
use super::listing::{check_display, listing, Started};
use super::ranges::Ranges;
use super::retarget::InnerOrder;

pub(super) struct AliasedControl {
    pub(super) meta: ControlMeta,
    pub(super) module_id: String,
    pub(super) key: String,
    /// How the name's value lands in this entry's control, when the entry
    /// declares a `target_range` (see `entries`).
    map: Option<TargetMap>,
    /// The name's range, when an entry of it maps it: the name then keeps
    /// its own value, which no inner control holds.
    mapped: Option<(f32, f32)>,
}

impl AliasedControl {
    /// What this entry is handed of `value`, a value of its name: held
    /// within the name's range and mapped when the entry maps it, else
    /// `value` as is.
    fn handed(&self, value: ControlValue) -> ControlValue {
        match (self.map, self.mapped, &value) {
            (Some(map), Some((min, max)), ControlValue::Number(number)) => {
                ControlValue::Number(map.forward(number.max(min).min(max)))
            }
            _ => value,
        }
    }

    /// Whether this entry maps the value it is handed.
    pub(super) fn maps(&self) -> bool {
        self.map.is_some() || self.mapped.is_some()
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
/// so reads and writes never lock the directory (an outer scheduler may
/// write an exposed control from the audio thread). The copy cannot drift:
/// the internal runtime that could add or remove inner modules is gone, and
/// nothing here mutates the directory, so its contents are fixed from build
/// on. Validation and the inner setters therefore resolve against the same
/// directory.
pub(super) struct DevelopmentControlSurface {
    pub(super) controls: Vec<AliasedControl>,
    pub(super) surfaces: IndexMap<String, ControlSurfaceInstance>,
    /// Keeps the internal directory alive for inner schedulers. Locked only
    /// once, at build; held after that only for its ownership, so never
    /// touched on the audio thread.
    #[allow(dead_code)]
    pub(super) directory: SurfaceDirectory,
    /// The exposed controls reaching declared inner controls (see
    /// `declared_controls`): written as the development's own requests.
    pub(super) declared: Option<DeclaredSurface>,
    /// What a payload's inner order is computed from (see `retarget`).
    pub(super) order: InnerOrder,
    /// Whether its declared part and every inner control it aliases are
    /// checked alike on any instance built alike (see
    /// [`ControlSurface::rules_fixed_at_build`]): its own listing is fixed
    /// at build, so then its whole surface is. Its inner surfaces are fixed
    /// from build on (see the type docs), so this is read once.
    rules_fixed: bool,
    /// The names whose entries reach inner modules built alike, when its
    /// rules are fixed at build: the first entry checks a write for all
    /// (see `alike`).
    pub(super) alike: HashSet<String>,
    /// Each name's first entry in `controls`, in order: what it lists.
    listed: Vec<usize>,
    /// Whether any name it lists is a payload of its declared part: only
    /// then can a write show through another name (see `set_undeclared`).
    payloads: bool,
    /// Held by a declared key's write from its ranking through its
    /// delivery: so a write that loses offline almost always loses before
    /// it records or writes anything (see `DeclaredSurface::admits`), and
    /// the order each payload write carries counts every write before it.
    writing: Mutex<()>,
    /// Set when `voice_count` built it (see `carry`).
    pub(super) voiced: Option<super::carry::VoicedSurface>,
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
        let mut controls = Vec::with_capacity(definition.controls.len());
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
            controls.push(AliasedControl {
                meta,
                module_id: control.module.clone(),
                key: control.control.clone(),
                map,
                mapped: range.filter(|_| named.mapped(&control.name)),
            });
        }
        // Each entry with what its name lists: its first entry's listing.
        let listed: Vec<_> = (definition.controls.iter())
            .filter_map(|control| {
                let first = controls
                    .iter()
                    .find(|aliased| aliased.meta.key == control.name)?;
                Some((control, &first.meta))
            })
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
        let mut seen = HashSet::new();
        let listed = (0..controls.len())
            .filter(|&at| seen.insert(controls[at].meta.key.as_str()))
            .collect();
        let payloads = (declared.as_ref())
            .is_some_and(|d| (controls.iter()).any(|control| d.is_payload(&control.meta.key)));

        Ok(Self {
            controls,
            surfaces,
            directory,
            declared,
            order,
            rules_fixed,
            alike,
            listed,
            payloads,
            writing: Mutex::new(()),
            voiced: None,
            shape: None,
            keeping: None,
        })
    }

    /// The range of `key`, when an entry of it maps it (see `entries`).
    fn mapped(&self, key: &str) -> Option<(f32, f32)> {
        let entry = self.controls.iter().find(|entry| entry.meta.key == key)?;
        entry.mapped
    }

    /// The declared part, when `key` is one of its controls.
    pub(super) fn declared(&self, key: &str) -> Option<&DeclaredSurface> {
        let declared = self.declared.as_ref()?;
        declared.declares(key).then_some(declared)
    }

    fn lookup(&self, key: &str) -> Result<(&AliasedControl, &ControlSurfaceInstance), String> {
        let control = self
            .controls
            .iter()
            .find(|entry| entry.meta.key == key)
            .ok_or_else(|| format!("Unknown control: {}", key))?;
        let surface = self
            .surfaces
            .get(&control.module_id)
            .ok_or_else(|| format!("Unknown control module: {}", control.module_id))?;
        Ok((control, surface))
    }

    /// The entries of `key` a write's check reads: the first alone when
    /// they reach modules built alike, every one otherwise.
    fn checked<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a AliasedControl> {
        let entries = (self.controls.iter()).filter(move |entry| entry.meta.key == key);
        entries.take(match self.alike.contains(key) {
            true => 1,
            false => usize::MAX,
        })
    }

    /// Each control `key` aliases, with its module's surface.
    pub(super) fn aliases<'a>(
        &'a self,
        key: &'a str,
    ) -> impl Iterator<Item = (&'a AliasedControl, &'a ControlSurfaceInstance)> {
        (self.controls.iter())
            .filter(move |entry| entry.meta.key == key)
            .filter_map(|control| Some((control, self.surfaces.get(&control.module_id)?)))
    }
}

impl ControlSurface for DevelopmentControlSurface {
    fn controls(&self) -> Vec<ControlMeta> {
        // A key may alias several internal controls (an explicit fan-out);
        // list it once.
        (self.listed.iter())
            .map(|&at| {
                let mut meta = self.controls[at].meta.clone();
                // Each key lists the value it holds now, as a module's own
                // surface does, a payload key what it was last written as;
                // an event holds none.
                if !meta.event {
                    if let Ok(now) = self.get_control(&meta.key) {
                        meta.default = now;
                    }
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
        match self.controls.iter().find(|entry| entry.meta.key == key) {
            Some(entry) => value.coerced_to(&entry.meta.kind),
            None => value,
        }
    }

    fn get_control(&self, key: &str) -> Result<ControlValue, String> {
        // Until the development runs, a declared control's writes wait in
        // its own cells; after, its first alias holds what was applied.
        // A payload key is read back from what it was last written as.
        // A mapped key reads its own value, which no alias holds.
        let keeping = (self.keeping.as_ref()).is_some_and(|k| k.load(Ordering::Acquire));
        if let Some(declared) = self.declared(key) {
            if declared.is_building()
                || keeping
                || declared.is_payload(key)
                || self.mapped(key).is_some()
            {
                return declared.get_control(key);
            }
        }
        let (control, surface) = self.lookup(key)?;
        surface.get_control(&control.key)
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
        // A development may list the same key several times to fan a control
        // out across internal modules (e.g. one `decay` reaching every voice
        // of a bank); apply the write to every aliased target. Undeclared
        // aliases are written here; declared ones take it as one request
        // for the development. Every alias of a declared key is checked
        // first, so a value one of them cannot hold changes none of them.
        // A key reaching undeclared aliases alone is written through their
        // setters, which check what they take.
        //
        // Ranked first: offline, a write that loses to a higher-ranked one
        // at this sample loses before it records or writes anything. The
        // writing lock keeps the ranking standing against every other
        // front door until the write is delivered; only a request log's
        // replay can still take the control in between, and a write it
        // overtakes loses as it is applied. The declared part then goes
        // first: its delivery can still fail (a full request queue, a
        // module being installed) or lose so, and a write not applied must
        // leave the undeclared aliases as they were. Once it applies the
        // undeclared aliases, already checked, take the value. A payload's one alias
        // records it before delivery, and `write_payload` undoes that.
        if let Some(declared) = self.declared(key) {
            self.validate_control(key, &value, &self.surfaces)?;
            let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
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

    /// Writes `key`'s undeclared aliases, and theirs in a
    /// nested development, on this (control) thread.
    fn set_undeclared(&self, key: &str, value: ControlValue) -> Result<(), String> {
        let mut found = false;
        for control in self.controls.iter().filter(|entry| entry.meta.key == key) {
            let surface = self
                .surfaces
                .get(&control.module_id)
                .ok_or_else(|| format!("Unknown control module: {}", control.module_id))?;
            surface.set_undeclared(&control.key, control.handed(value.clone()))?;
            found = true;
        }
        // A payload written through an outer development reads back as
        // written through every key on the same inner control, as its
        // alias does.
        if let Some(declared) = (self.declared.as_ref()).filter(|_| self.payloads) {
            for shared in self.shared_payload_keys(key) {
                declared.show_payload(shared, value.clone());
            }
        }
        if found {
            Ok(())
        } else {
            Err(format!("Unknown control: {}", key))
        }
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
        let reaches = |control: &&AliasedControl| {
            (self.surfaces.get(&control.module_id))
                .is_some_and(|inner| inner.writes_undeclared(&control.key))
        };
        self.controls
            .iter()
            .filter(|entry| entry.meta.key == key)
            .any(|control| reaches(&control))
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
        let aliases = self
            .controls
            .iter()
            .filter(|entry| entry.meta.key == key)
            .map(|control| {
                let alias = self.surfaces.get(&control.module_id)?;
                let alias = alias.automation(&control.key)?;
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

    /// The range every inner control `key` aliases holds, when they all
    /// hold the same one; `None` otherwise, as each alias then clamps a
    /// write for itself. A mapped key holds its own range.
    fn held_range(&self, key: &str) -> Option<(f32, f32)> {
        if let Some(range) = self.mapped(key) {
            return Some(range);
        }
        let mut ranges = self.checked(key).map(|entry| {
            let surface = self.surfaces.get(&entry.module_id)?;
            surface.held_range(&entry.key)
        });
        let first = ranges.next()??;
        ranges.all(|range| range == Some(first)).then_some(first)
    }

    fn rules_fixed_at_build(&self) -> bool {
        self.rules_fixed
    }

    fn refuses_writes(&self, key: &str) -> bool {
        (self.lookup(key)).is_ok_and(|(control, surface)| surface.refuses_writes(&control.key))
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
        let mut found = false;
        for control in self.checked(key) {
            let surface = self
                .surfaces
                .get(&control.module_id)
                .ok_or_else(|| format!("Unknown control module: {}", control.module_id))?;
            // A mapped entry is asked about the value it would be handed.
            let handed = control.handed(value.clone());
            surface.validate_control(&control.key, &handed, &self.surfaces)?;
            found = true;
        }
        if found {
            Ok(())
        } else {
            Err(format!("Unknown control: {}", key))
        }
    }
}
