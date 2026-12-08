//! What a batch is checked against on a running invention: its modules'
//! ports and controls, and its current registry.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::invention::audio_assets::AudioControls;
use crate::invention::builder::resolve_invention_assets;
use crate::invention::declared::{DeclaredSurface, Route};
use crate::invention::edits::{EditFacts, ModuleFacts};
use crate::invention::format::{Invention, ModuleSpec};
use crate::invention::orchestration::ModulePorts;
use crate::invention::publish::PendingWrite;
use crate::invention::reload::LoadedDevelopments;
use crate::invention::runtime::{ControlSurfaceInstance, RunningInvention};
use crate::module_config::ConfigKey;
use crate::modules::control_scheduler::name_unattached_from_handles;
use crate::traits::{ControlSurface, ControlSurfaceMap};
use crate::{ControlKind, ControlValue, GraphModule, ModuleRegistry};

/// The running invention's facts, read once when the batch starts, so every
/// edit is checked against the same view of the graph.
pub(super) struct LiveFacts {
    registry: Arc<ModuleRegistry>,
    /// Which controls load the audio they name, as `registry` declares them.
    audio: AudioControls,
    sample_rate: u32,
    ports: IndexMap<String, ModulePorts>,
    surfaces: IndexMap<String, ControlSurfaceInstance>,
    /// The retained document with no modules: its assets and source path,
    /// which an added module's config is resolved against.
    assets: Invention,
    /// The developments the running document declares, which say what an
    /// added instance's config keys name.
    developments: Arc<LoadedDevelopments>,
    /// The control surface of each module `describe` built for the batch,
    /// by id; the latest build for an id replaces an earlier one. The
    /// batch's writes to an added module are made on it, in order.
    described: HashMap<String, Option<ControlSurfaceInstance>>,
    /// Each running module's type and config as authored, for building the
    /// throwaway copy a batch writes to.
    authored: HashMap<String, (String, serde_json::Value)>,
    /// Each running module's authored writes still waiting to apply, as
    /// key and value, oldest first: the document records them only once
    /// they apply, and the batch's writes follow them.
    waiting: HashMap<String, Vec<(String, ControlValue)>>,
    /// A throwaway copy of each running module the batch writes whose rules
    /// a written value can change, built in validation mode from its
    /// authored config, with the batch's writes so far made on it in order.
    /// A write to any other running module is checked on the module itself,
    /// which every check reads the same as a copy would. The running module
    /// is never written before the commit.
    provisional: HashMap<String, ControlSurfaceInstance>,
    /// The module each declared copy above (provisional or described) was
    /// built with, so each write is applied to it as made: the edits after
    /// a whole scale see the count and positions it set.
    copies: HashMap<String, GraphModule>,
    /// Running modules whose authored config no longer builds a copy (a
    /// sample file deleted since it loaded): their writes are checked on
    /// the running module instead.
    unbuildable: HashSet<String>,
}

/// What a batch is checked against in a graph, read once as it starts.
pub(crate) struct GraphFacts {
    pub(crate) registry: Arc<ModuleRegistry>,
    pub(crate) sample_rate: u32,
    pub(crate) ports: IndexMap<String, ModulePorts>,
    pub(crate) surfaces: IndexMap<String, ControlSurfaceInstance>,
    pub(crate) developments: Arc<LoadedDevelopments>,
}

impl LiveFacts {
    pub(super) fn new(
        running: &RunningInvention,
        document: &Invention,
        pending: Vec<PendingWrite>,
    ) -> Self {
        let graph = GraphFacts {
            registry: running.registry(),
            sample_rate: running.sample_rate,
            ports: running.module_ports.lock().unwrap().clone(),
            surfaces: running.control_surfaces.lock().unwrap().clone(),
            developments: running.definitions().loaded().clone(),
        };
        Self::of(graph, document, pending)
    }

    /// The facts of `graph`, a running invention's or an offline render's,
    /// whose retained document is `document`, with `pending`, its authored
    /// writes still waiting to apply.
    pub(super) fn of(graph: GraphFacts, document: &Invention, pending: Vec<PendingWrite>) -> Self {
        let assets = Invention {
            modules: Vec::new(),
            connections: Vec::new(),
            developments: Vec::new(),
            ..document.clone()
        };
        let authored = document
            .modules
            .iter()
            .map(|spec| {
                let typed = (spec.module_type.clone(), spec.config.clone());
                (spec.id.clone(), typed)
            })
            .collect();
        let mut waiting: HashMap<String, Vec<(String, ControlValue)>> = HashMap::new();
        for write in pending {
            if let Some(authoring) = write.authored {
                let module = waiting.entry(write.module_id).or_default();
                module.push((write.key, authoring.value));
            }
        }
        Self {
            audio: AudioControls::of(graph.registry.clone()),
            registry: graph.registry,
            sample_rate: graph.sample_rate,
            ports: graph.ports,
            surfaces: graph.surfaces,
            assets,
            developments: graph.developments,
            described: HashMap::new(),
            authored,
            waiting,
            provisional: HashMap::new(),
            copies: HashMap::new(),
            unbuildable: HashSet::new(),
        }
    }

    /// The throwaway copies of the running modules the batch wrote, with
    /// every write made: what the later checks see for those modules.
    pub(super) fn into_provisional(self) -> ControlSurfaceMap {
        self.provisional.into_iter().collect()
    }

    /// Module `id`'s surface as `writable` finds it: a module the batch
    /// added (perhaps replacing one written earlier) before a running
    /// one's copy.
    fn found(&self, id: &str) -> Option<&ControlSurfaceInstance> {
        match self.described.get(id) {
            Some(described) => described.as_ref(),
            None => (self.provisional.get(id)).or_else(|| self.surfaces.get(id)),
        }
    }

    /// Keeps `module` beside its copy's declared surface, bound as it is
    /// built: the copy's writes stage until applied (see `apply_on_copy`).
    fn keep_copy(&mut self, id: &str, surface: &ControlSurfaceInstance, module: GraphModule) {
        match declared_surface(surface) {
            Some(_) => self.copies.insert(id.to_string(), module),
            None => self.copies.remove(id),
        };
    }

    /// Applies what a copy's declared surface staged to the module it was
    /// built with, in the order written, still building: a payload (a whole
    /// scale) then rewrites the cells the next write is checked against.
    fn apply_on_copy(&mut self, id: &str, surface: &ControlSurfaceInstance) {
        if let (Some(declared), Some(module)) = (declared_surface(surface), self.copies.get_mut(id))
        {
            declared.bind(Route::Building(Vec::new()), module.module_mut());
        }
    }

    /// The running module `id`, when the batch checks its writes on it
    /// rather than on a throwaway copy: one that survives (the batch has
    /// not added, replaced or copied it) and whose rules are fixed at build
    /// (see [`ControlSurface::rules_fixed_at_build`]), so a copy built as
    /// authored would answer every check of a write alike, whatever values
    /// the running one holds. Builds nothing; its writes are not made on
    /// it, as no check after them could read them.
    fn running_alike(&self, id: &str) -> Option<&ControlSurfaceInstance> {
        let copied = self.described.contains_key(id) || self.provisional.contains_key(id);
        if copied || !self.authored.contains_key(id) {
            return None;
        }
        (self.surfaces.get(id)).filter(|surface| surface.rules_fixed_at_build())
    }

    /// The surface a write to `id` lands on at this point in the batch: the
    /// described instance of a module the batch added, or the throwaway copy
    /// of a running one whose rules a value can change, built on first use.
    fn writable(&mut self, id: &str) -> Result<ControlSurfaceInstance, String> {
        if let Some(surface) = self.described.get(id) {
            return surface
                .clone()
                .ok_or_else(|| "the module has no controls".to_string());
        }
        if let Some(surface) = self.provisional.get(id) {
            return Ok(surface.clone());
        }
        let (module_type, config) = self
            .authored
            .get(id)
            .cloned()
            .ok_or_else(|| "the module is not in the authored document".to_string())?;
        if self.unbuildable.contains(id) {
            return Err("the module's authored config does not build".to_string());
        }
        let built = self.resolve(id, &module_type, &config).and_then(|config| {
            self.registry
                .for_validation()
                .build(&module_type, self.sample_rate, &config)
                .map_err(|error| error.to_string())
        });
        let built = match built {
            Ok(built) => built,
            Err(error) => {
                if self.surfaces.contains_key(id) {
                    self.unbuildable.insert(id.to_string());
                }
                return Err(error);
            }
        };
        name_unattached_from_handles(id, &built.handles);
        let surface = built
            .control_surface
            .ok_or_else(|| "the module has no controls".to_string())?;
        restore_authored(surface.as_ref(), &config);
        self.keep_copy(id, &surface, built.module);
        // Then the authored writes made and not yet applied (a count that
        // sizes other controls, say), which the document does not hold yet;
        // a value the copy refuses is left as built.
        if let Some(waiting) = self.waiting.get(id) {
            for (key, value) in waiting {
                let _ = surface.set_control(key, value.clone());
            }
            self.apply_on_copy(id, &surface);
        }
        self.provisional.insert(id.to_string(), surface.clone());
        Ok(surface)
    }

    /// The directory as the batch has it at this point: each of `modules`
    /// (the candidate's, at the edit being checked) as described, as its
    /// throwaway copy, or as running.
    fn directory_now(&self, modules: &[&str]) -> ControlSurfaceMap {
        modules
            .iter()
            .filter_map(|id| {
                let surface = match self.described.get(*id) {
                    Some(surface) => surface.clone(),
                    None => self
                        .provisional
                        .get(*id)
                        .or_else(|| self.surfaces.get(*id))
                        .cloned(),
                };
                Some((id.to_string(), surface?))
            })
            .collect()
    }

    /// The control-surface directory as `candidate` leaves it, as far as
    /// the batch's checks can tell: the running modules it keeps, and the
    /// modules `describe` built for the ones it adds or replaces. A module
    /// a later edit rebuilds from a changed config is in it as described.
    pub(super) fn directory_after(&self, candidate: &Invention) -> ControlSurfaceMap {
        candidate
            .modules
            .iter()
            .filter_map(|spec| {
                let surface = match self.described.get(&spec.id) {
                    Some(surface) => surface.clone(),
                    None => self
                        .provisional
                        .get(&spec.id)
                        .or_else(|| self.surfaces.get(&spec.id))
                        .cloned(),
                };
                Some((spec.id.clone(), surface?))
            })
            .collect()
    }

    /// `config` with its `$asset` and audio asset references resolved as the
    /// document's own modules are: against the retained document's assets,
    /// relative to its source path.
    fn resolve(
        &self,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let mut probe = self.assets.clone();
        probe.modules.push(ModuleSpec {
            id: id.to_string(),
            module_type: module_type.to_string(),
            name: None,
            config: config.clone(),
        });
        let developments = Some(self.developments.clone());
        let (resolved, _) = resolve_invention_assets(probe, developments, Some(&*self.registry))
            .map_err(|error| error.to_string())?;
        Ok(resolved
            .modules
            .into_iter()
            .next()
            .map(|spec| spec.config)
            .unwrap_or_default())
    }
}

impl EditFacts for LiveFacts {
    fn config_keys(&self, module_type: &str) -> &'static [ConfigKey] {
        self.registry.config_keys(module_type)
    }

    fn names_audio(&self, module_type: &str, key: &str) -> bool {
        self.audio.names_audio(module_type, key)
    }

    fn module(&self, id: &str) -> Option<ModuleFacts> {
        let ports = self.ports.get(id)?;
        Some(ModuleFacts {
            inputs: ports.inputs.clone(),
            outputs: ports.outputs.clone(),
            controls: self
                .provisional
                .get(id)
                .or_else(|| self.surfaces.get(id))
                .map(|surface| {
                    surface
                        .controls()
                        .into_iter()
                        .map(|meta| (meta.key, meta.kind))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    fn has_type(&self, module_type: &str) -> bool {
        self.registry.has_type(module_type)
    }

    /// Builds a throwaway instance of the module, from its config with its
    /// assets resolved, in validation mode: nothing it builds activates an
    /// output (a recording's file, say), so checking a batch never disturbs
    /// what is playing. Its surface is kept for [`Self::directory_after`];
    /// the commit builds the module again for real.
    fn describe(
        &mut self,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Result<ModuleFacts, String> {
        let config = self.resolve(id, module_type, config)?;
        let built = self
            .registry
            .for_validation()
            .build(module_type, self.sample_rate, &config)
            .map_err(|error| error.to_string())?;
        name_unattached_from_handles(id, &built.handles);
        let facts = ModuleFacts::from_instance(
            &built.module,
            built.control_surface.as_deref().map(|surface| surface as _),
        );
        if let Some(surface) = &built.control_surface {
            self.keep_copy(id, surface, built.module);
        }
        self.described.insert(id.to_string(), built.control_surface);
        Ok(facts)
    }

    fn forget(&mut self, id: &str) {
        self.described.remove(id);
        self.provisional.remove(id);
        self.copies.remove(id);
    }

    fn authored_controls(&mut self, id: &str) -> Option<BTreeMap<String, ControlKind>> {
        // Listed as authored by the running module itself: see `module`.
        if self.running_alike(id).is_some() {
            return None;
        }
        let surface = self.writable(id).ok()?;
        let controls = surface
            .controls()
            .into_iter()
            .map(|meta| (meta.key, meta.kind))
            .collect();
        Some(controls)
    }

    fn is_event(&self, id: &str, key: &str) -> bool {
        (self.found(id).and_then(|surface| surface.declaration(key)))
            .is_some_and(|declared| declared.decl.event)
    }

    fn is_whole(&self, id: &str, key: &str) -> bool {
        self.found(id).is_some_and(|surface| surface.is_whole(key))
    }

    fn whole_write(
        &mut self,
        id: &str,
        key: &str,
        value: &ControlValue,
    ) -> Option<Result<(String, ControlValue), String>> {
        if let Some(running) = self.running_alike(id) {
            return running.whole_write(key, value);
        }
        self.writable(id).ok()?.whole_write(key, value)
    }

    fn held_range(&mut self, id: &str, key: &str) -> Option<(f32, f32)> {
        if let Some(running) = self.running_alike(id) {
            return running.held_range(key);
        }
        self.writable(id).ok()?.held_range(key)
    }

    fn write_control(
        &mut self,
        id: &str,
        key: &str,
        value: &ControlValue,
        modules: &[&str],
    ) -> Result<Option<BTreeMap<String, ControlKind>>, String> {
        // Checked on the running module, which no directory reaches past
        // (its rules are fixed), and not made: it changes nothing a later
        // check reads.
        if let Some(running) = self.running_alike(id) {
            running.validate_control(key, value, &ControlSurfaceMap::new())?;
            return Ok(None);
        }
        let surface = match self.writable(id) {
            Ok(surface) => surface,
            // A running module whose authored config no longer builds (a
            // sample file deleted since it loaded) is checked as it runs,
            // write by write, without tracking what each write changes.
            Err(_) if self.unbuildable.contains(id) => {
                let live = self
                    .surfaces
                    .get(id)
                    .cloned()
                    .ok_or("the module has no controls")?;
                live.validate_control(key, value, &self.directory_now(modules))?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        // The module's own rules, and what only the directory can tell (a
        // schedule's targets), checked at this write, not just for the
        // control's final value.
        let mut directory = self.directory_now(modules);
        directory.insert(id.to_string(), surface.clone());
        surface.validate_control(key, value, &directory)?;
        // Then made on the copy, so the edits after it see what it changed.
        // A setter can still fail where the rules pass, on what is left to
        // the write itself (a sample that does not load): that is reported
        // when the write is made at commit, and the copy keeps its state.
        let _ = surface.set_control(key, value.clone());
        self.apply_on_copy(id, &surface);
        let controls = surface
            .controls()
            .into_iter()
            .map(|meta| (meta.key, meta.kind))
            .collect();
        Ok(Some(controls))
    }
}

fn declared_surface(surface: &ControlSurfaceInstance) -> Option<&DeclaredSurface> {
    surface.as_any()?.downcast_ref::<DeclaredSurface>()
}

/// Brings a throwaway copy built from `config` to the control values its
/// authored writes recorded there: a factory that does not read one of its
/// controls' keys from its config (a count that sizes other controls, say)
/// would otherwise leave the copy short of what the running module has.
/// Only values the build did not already give are set, unindexed keys (a
/// count) before indexed ones; a value the copy refuses is left as built.
fn restore_authored(surface: &dyn crate::ControlSurface, config: &serde_json::Value) {
    let Some(entries) = config.as_object() else {
        return;
    };
    let mut keys: Vec<&String> = entries.keys().collect();
    keys.sort_by_key(|key| key.contains('.'));
    for key in keys {
        let Some(value) = crate::traits::exact_number::json_scalar(&entries[key.as_str()]) else {
            continue;
        };
        if !surface.controls().iter().any(|meta| &meta.key == key) {
            continue;
        }
        let value = surface.coerce_value(key, value);
        if surface.get_control(key).ok().as_ref() == Some(&value) {
            continue;
        }
        let _ = surface.set_control(key, value);
    }
}
