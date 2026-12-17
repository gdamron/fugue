//! Invention builder for creating modular synthesis setups.

use crate::invention::format::Invention;
use crate::invention::handles::InventionHandles;
use crate::invention::reload::{DevelopmentDefinitions, LoadedDevelopments};
use crate::invention::runtime::{
    validate_input_port, validate_output_port, ControlSurfaceInstance, InventionRuntime,
    ModuleInstance,
};
use crate::invention::state::{RuntimeConnectionInfo, RuntimeModuleInfo, RuntimeState};
use crate::registry::ModuleRegistry;
use crate::{GraphModule, ModuleFactory};
use indexmap::IndexMap;
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::development::DevelopmentFactory;
use super::graph::RoutingConnection;

mod assets;
mod development_definitions;

#[cfg(test)]
use assets::resolve_asset_refs;
pub(crate) use assets::resolve_invention_assets;
// The package content store reaches these two, and it is native only.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use assets::resolve_json_assets;
pub(crate) use development_definitions::load_development_definition;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use development_definitions::resolve_development_path;

/// Result type for building modules, containing modules, sinks, and handles.
type BuildModulesResult = (
    IndexMap<String, ModuleInstance>,
    Vec<String>,
    IndexMap<String, ControlSurfaceInstance>,
    InventionHandles,
    Vec<super::load_warnings::Warning>,
    IndexMap<String, Arc<super::sample_loading::ModuleLoads>>,
);

/// Invention builder that uses named port routing.
///
/// Modules are connected via explicit port names rather than type-based routing.
/// The builder uses a registry to construct modules from their type names.
pub struct InventionBuilder {
    sample_rate: u32,
    registry: ModuleRegistry,
    registered: Arc<Mutex<HashSet<String>>>,
    /// The developments the document being built declares, as loaded, for
    /// a nested build; `None` for a document's own build, which loads them.
    loaded: Option<Arc<LoadedDevelopments>>,
    /// The invention seed for random sources left unseeded (see
    /// [`Self::with_seed`]); `None` builds them from entropy, or under the
    /// seed of the build this one is nested in.
    seed: Option<u64>,
}

impl InventionBuilder {
    /// Creates a new invention builder with the default module registry.
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            registry: ModuleRegistry::default(),
            registered: Arc::new(Mutex::new(HashSet::new())),
            loaded: None,
            seed: None,
        }
    }

    /// Creates a new invention builder with a custom module registry.
    pub fn with_registry(sample_rate: u32, registry: ModuleRegistry) -> Self {
        Self {
            sample_rate,
            registry,
            registered: Arc::new(Mutex::new(HashSet::new())),
            loaded: None,
            seed: None,
        }
    }

    /// Creates a new invention builder sharing the given registered-developments set.
    /// Used internally by `DevelopmentFactory` so nested builds share the same guard,
    /// and build the developments the definition declares from `loaded`, as
    /// loaded with the outermost document, rather than reading them again.
    pub(crate) fn with_registry_and_registered(
        sample_rate: u32,
        registry: ModuleRegistry,
        registered: Arc<Mutex<HashSet<String>>>,
        loaded: Arc<LoadedDevelopments>,
    ) -> Self {
        Self {
            sample_rate,
            registry,
            registered,
            loaded: Some(loaded),
            seed: None,
        }
    }

    /// Builds under the invention seed `seed`: every melody, chance and
    /// noise module the document leaves unseeded, here and inside its
    /// developments, plays a stream derived from `seed` and its module id
    /// rather than one from entropy, so two builds play alike. Modules with
    /// a seed of their own keep it (a melody or chance module later set to
    /// no seed restarts from its derived stream), and the document is left
    /// as written.
    /// Modules a later edit or reload builds are not covered.
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = Some(seed);
        self
    }

    /// Builds from the developments already loaded for the document (its own
    /// declarations, recursively) rather than loading them again.
    pub(crate) fn with_loaded(mut self, loaded: Arc<LoadedDevelopments>) -> Self {
        self.loaded = Some(loaded);
        self
    }

    /// The registry with `invention`'s developments registered exactly as
    /// [`Self::build`] registers them, building no module.
    pub(crate) fn register_developments_only(
        mut self,
        invention: &Invention,
    ) -> Result<ModuleRegistry, Box<dyn std::error::Error>> {
        let loaded = match &self.loaded {
            Some(loaded) => loaded.clone(),
            None => Arc::new(LoadedDevelopments::load(invention)?),
        };
        self.register_developments(invention, &loaded)?;
        Ok(self.registry)
    }

    /// Builds and prepares an invention for execution.
    ///
    /// Returns both the runtime (for starting audio) and handles (for runtime control).
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let invention = Invention::from_file("my_invention.json")?;
    /// let builder = InventionBuilder::new(44100);
    /// let (runtime, handles) = builder.build(invention)?;
    ///
    /// // Get control handles before starting
    /// let tempo: Tempo = handles.get("clock.tempo").expect("no tempo");
    ///
    /// // Start audio
    /// let running = runtime.start()?;
    ///
    /// // Control while running
    /// tempo.set_bpm(140.0);
    /// ```
    pub fn build(
        self,
        invention: Invention,
    ) -> Result<(InventionRuntime, InventionHandles), Box<dyn std::error::Error>> {
        // A build nested in another (a development's, a planning copy's)
        // leaves what its sample instruments load to the outermost one.
        let outermost = !super::sample_loading::collecting();
        let planned = match outermost {
            true => self.plan_ahead(&invention),
            false => Default::default(),
        };
        let built = super::seeding::seeded(self.seed, || self.build_seeded(invention))?;
        if outermost {
            super::sample_loading::settle(&built.0, planned)?;
        }
        Ok(built)
    }

    /// Plans which recordings the piece's `"as_needed"` instruments need,
    /// before it is built (see `super::sample_loading::plan_ahead`). A
    /// document whose developments do not load plans nothing: its build
    /// refuses it.
    fn plan_ahead(&self, invention: &Invention) -> super::sample_loading::Planned {
        let registered = self.registered.lock().unwrap().clone();
        let builder = InventionBuilder {
            sample_rate: self.sample_rate,
            registry: self.registry.clone(),
            registered: Arc::new(Mutex::new(registered)),
            loaded: self.loaded.clone(),
            seed: self.seed,
        };
        match builder.register_developments_only(invention) {
            Ok(registry) => {
                super::sample_loading::plan_ahead(&registry, invention, self.sample_rate, self.seed)
            }
            Err(_) => Default::default(),
        }
    }

    fn build_seeded(
        mut self,
        mut invention: Invention,
    ) -> Result<(InventionRuntime, InventionHandles), Box<dyn std::error::Error>> {
        let base_registry = self.registry.clone();
        // A document's own controls take effect when it is built as a
        // development, and are refused here as a partial range in a
        // development is refused when it is loaded.
        super::format::refuse_partial_ranges(
            &(invention.source_path.as_deref())
                .map_or(String::new(), |path| format!("{}: ", path.display())),
            &invention,
        )?;
        // A layout entry that places no module of this document, a main
        // clock naming none of its clocks, or a name that cannot name a
        // module, is dropped from it with a warning; the piece loads all the
        // same.
        let mut unplaced = invention.settle_presentation();
        // Retain the authored document (before asset resolution) so the
        // runtime can be saved back to disk without inlining `$asset`
        // references or losing developments, title, and the exposed sections.
        let mut document = invention.clone();
        let (invention, loaded) =
            resolve_invention_assets(invention, self.loaded.clone(), Some(&self.registry))?;
        // An override that no longer places a module of a development the
        // piece borrows is dropped from it with a warning, as above.
        let (development_definitions, overridden) =
            DevelopmentDefinitions::of(loaded.clone()).settling(&mut document);
        unplaced.extend(overridden);
        self.register_developments(&invention, &loaded)?;
        self.validate_invention(&invention)?;

        // Build all module instances (including sinks)
        let (modules, sinks, control_surfaces, handles, mut warnings, sample_loads) =
            self.build_modules(&invention)?;
        // The controls the piece asks to show are read against what was
        // built, so a development's exposed controls count as its own.
        invention.refuse_unreadable_shown(&control_surfaces)?;
        warnings.extend(
            unplaced
                .into_iter()
                .map(super::load_warnings::Warning::of_document),
        );
        // A build nested in a development's reports through the module it
        // builds (see `load_warnings`); the outermost one says them.
        if !super::load_warnings::collecting() {
            for warning in &warnings {
                eprintln!("Warning: {warning}");
            }
        }

        // Share the control-surface directory now so control schedulers can
        // resolve their schedules against it (and re-resolve live edits
        // through the same directory the runtime serves). A schedule that
        // fails to resolve is a load error.
        let control_surfaces = Arc::new(Mutex::new(control_surfaces));
        for spec in &invention.modules {
            if spec.module_type != crate::modules::control_scheduler::CONTROL_SCHEDULER_TYPE_ID {
                continue;
            }
            let controls: crate::modules::ControlSchedulerControls = handles
                .get(&format!("{}.controls", spec.id))
                .ok_or_else(|| {
                    format!(
                        "control_scheduler '{}' is missing its controls handle",
                        spec.id
                    )
                })?;
            controls
                .attach(&spec.id, &control_surfaces)
                .map_err(|err| format!("control_scheduler '{}': {}", spec.id, err))?;
        }

        // Warn if no sink modules (invention will run but produce silence).
        // Asked of the registry too: a validation build makes inert
        // stand-ins for sinks that write files or streams.
        let has_sink = !sinks.is_empty()
            || invention
                .modules
                .iter()
                .any(|spec| self.registry.is_sink(&spec.module_type));
        if !has_sink && invention.outputs.is_empty() {
            eprintln!(
                "Warning: Invention '{}' has no sink modules or outputs. Audio output will be silent.",
                invention.title.as_deref().unwrap_or("untitled")
            );
        }

        // Build the routing graph
        let routing = self.build_routing(&invention, &modules)?;

        let mut state = self.build_runtime_state(&invention, document);
        state.developments = development_definitions;
        state.load_warnings = warnings;
        state.sample_loads = super::sample_loading::SampleLoads::of(sample_loads);
        let state = Arc::new(Mutex::new(state));

        let runtime = InventionRuntime {
            modules,
            sinks,
            control_surfaces,
            routing,
            registry: self.registry,
            base_registry,
            sample_rate: self.sample_rate,
            state,
        };

        Ok((runtime, handles))
    }

    fn build_runtime_state(&self, invention: &Invention, document: Invention) -> RuntimeState {
        let mut modules = IndexMap::new();
        for spec in &invention.modules {
            modules.insert(
                spec.id.clone(),
                RuntimeModuleInfo {
                    id: spec.id.clone(),
                    module_type: spec.module_type.clone(),
                    config: spec.config.clone(),
                    name: None,
                },
            );
        }

        let connections = invention
            .connections
            .iter()
            .filter_map(|conn| {
                Some(RuntimeConnectionInfo {
                    from: conn.from.clone(),
                    from_port: conn.from_port.clone()?,
                    to: conn.to.clone(),
                    to_port: conn.to_port.clone()?,
                })
            })
            .collect();

        RuntimeState {
            modules,
            connections,
            sample_rate: self.sample_rate,
            running: false,
            paused: false,
            document: Some(document),
            #[cfg(not(target_arch = "wasm32"))]
            built_under: crate::pkg::lock::governing(),
            replacing: crate::registry::ReplacingKeys::of(&self.registry),
            audio: crate::invention::audio_assets::AudioControls::of(Arc::new(
                self.registry.clone(),
            )),
            written_since: Default::default(),
            performed: Default::default(),
            authored_epoch: 0,
            authored_log: Default::default(),
            load_warnings: Vec::new(),
            sample_loads: Default::default(),
            developments: Default::default(),
        }
    }

    fn validate_invention(&self, invention: &Invention) -> Result<(), Box<dyn std::error::Error>> {
        // Check all connections reference valid modules
        let module_ids: std::collections::HashSet<String> =
            invention.modules.iter().map(|m| m.id.clone()).collect();

        for conn in &invention.connections {
            if !module_ids.contains(&conn.from) {
                return Err(format!("Unknown source module: {}", conn.from).into());
            }
            if !module_ids.contains(&conn.to) {
                return Err(format!("Unknown destination module: {}", conn.to).into());
            }

            // Port names are required in modular system
            if conn.from_port.is_none() {
                return Err(format!("Missing from_port in connection from {}", conn.from).into());
            }
            if conn.to_port.is_none() {
                return Err(format!("Missing to_port in connection to {}", conn.to).into());
            }
        }

        Ok(())
    }

    fn build_modules(
        &self,
        invention: &Invention,
    ) -> Result<BuildModulesResult, Box<dyn std::error::Error>> {
        let mut modules = IndexMap::new();
        let mut sinks = Vec::new();
        let mut control_surfaces = IndexMap::new();
        let mut all_handles: HashMap<String, Arc<dyn Any + Send + Sync>> = HashMap::new();
        let mut warnings = Vec::new();
        let mut sample_loads = IndexMap::new();

        for spec in &invention.modules {
            // Build module via factory; a refusal names the module, and
            // refuses the whole document before anything plays.
            let (result, reported) = super::load_warnings::collected(|| {
                super::sample_loading::module_build(&spec.id, &mut sample_loads, || {
                    super::seeding::within_module(&spec.id, || {
                        self.registry
                            .build(&spec.module_type, self.sample_rate, &spec.config)
                    })
                })
            });
            let result = result.map_err(|error| format!("module '{}': {error}", spec.id))?;
            // What the build set aside without refusing it, named by module
            // as a refusal is.
            for mut warning in reported {
                warning.modules.insert(0, spec.id.clone());
                warnings.push(warning);
            }

            // If this is a sink, track its module id for output collection.
            if matches!(result.module, GraphModule::Sink(_)) {
                sinks.push(spec.id.clone());
            }

            // Store in modules collection
            modules.insert(spec.id.clone(), result.module);

            if let Some(control_surface) = result.control_surface {
                control_surfaces.insert(spec.id.clone(), control_surface);
            }

            // Collect handles with flat keys: "module_id.handle_name"
            for (handle_name, handle) in result.handles {
                let key = format!("{}.{}", spec.id, handle_name);
                all_handles.insert(key, handle);
            }
        }

        Ok((
            modules,
            sinks,
            control_surfaces,
            InventionHandles::new(all_handles),
            warnings,
            sample_loads,
        ))
    }

    fn build_routing(
        &self,
        invention: &Invention,
        modules: &IndexMap<String, ModuleInstance>,
    ) -> Result<Vec<RoutingConnection>, Box<dyn std::error::Error>> {
        let mut routing = Vec::new();

        for conn in &invention.connections {
            let from_port = conn.from_port.as_ref().ok_or("Missing from_port")?.clone();
            let to_port = conn.to_port.as_ref().ok_or("Missing to_port")?.clone();

            // Validate ports exist on modules
            if let Some(module) = modules.get(&conn.from) {
                validate_output_port(module, &from_port)?;
            }
            if let Some(module) = modules.get(&conn.to) {
                validate_input_port(module, &to_port)?;
            }

            routing.push(RoutingConnection {
                from_module: conn.from.clone(),
                from_port,
                to_module: conn.to.clone(),
                to_port,
            });
        }

        Ok(routing)
    }

    /// Registers a factory for each of the document's developments, from
    /// its declaration in `loaded`. Each factory carries the developments its
    /// own definition declares, so building it never reads the disk again.
    fn register_developments(
        &mut self,
        invention: &Invention,
        loaded: &LoadedDevelopments,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut aliases = std::collections::HashSet::new();
        let primitives = ModuleRegistry::default();
        for development in &invention.developments {
            if !aliases.insert(&development.name) || primitives.has_type(&development.name) {
                return Err(format!(
                    "duplicate_type_name: Choose another development alias: {}",
                    development.name
                )
                .into());
            }
            {
                let mut registered = self.registered.lock().unwrap();
                // The shared `registered` set is a guard across the whole
                // build chain, but each nested builder works on a registry
                // *snapshot*: a development registered by a sibling instance
                // is in the set without being in this registry, so it must
                // still be (re-)registered here. Skip only when this registry
                // already carries the factory.
                if registered.contains(&development.name)
                    && self.registry.has_type(&development.name)
                {
                    continue;
                }
                registered.insert(development.name.clone());
            }

            let (definition, scope) = match loaded.get(&development.name) {
                Some(loaded) => (loaded.definition.clone(), loaded.scope.clone()),
                None => {
                    let definition = load_development_definition(invention, development)?;
                    let scope = Arc::new(LoadedDevelopments::load(&definition)?);
                    (definition, scope)
                }
            };
            let factory = DevelopmentFactory {
                name: development.name.clone(),
                definition,
                registry: self.registry.clone(),
                registered: self.registered.clone(),
                loaded: scope,
                held_starts: Default::default(),
                probed: Default::default(),
                config_keys: Default::default(),
            };
            self.registry.register_boxed(
                development.name.clone(),
                Arc::new(factory) as Arc<dyn ModuleFactory>,
            );
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests;
