//! A development type as the registry builds it: its definition, and what
//! its instances share (the definition's starts, found once).

use std::any::Any;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use super::{config, definition_starts, probe, replacing, starting_values, voices};
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::invention::load_warnings;
use crate::invention::reload::LoadedDevelopments;
use crate::{Invention, ModuleRegistry};

pub(crate) struct DevelopmentFactory {
    pub(crate) name: String,
    pub(crate) definition: Invention,
    pub(crate) registry: ModuleRegistry,
    pub(crate) registered: Arc<Mutex<HashSet<String>>>,
    /// The developments `definition` declares, as loaded with the outermost
    /// document: nested developments build from these, never from disk again.
    pub(crate) loaded: Arc<LoadedDevelopments>,
    /// Where `definition` starts each ranged control it starts outside its
    /// range, and each mapped control (see `definition_starts`): found
    /// once, by building the definition, and shared by the factories
    /// rebuilt from this one.
    pub(crate) held_starts: Arc<OnceLock<definition_starts::DefinitionStarts>>,
    /// What its definition says of its exposed controls (which fire an
    /// event, the value each starts at): found once, without building the
    /// definition, and shared by the factories rebuilt from this one (see
    /// `probe`).
    pub(crate) probed: Arc<OnceLock<probe::Probed>>,
    /// Its config keys (see `replacing`): found once, on first asking, and
    /// shared by the factories rebuilt from this one, whose registries hold
    /// the same types.
    pub(crate) config_keys: Arc<OnceLock<&'static [crate::module_config::ConfigKey]>>,
}

impl DevelopmentFactory {
    /// This factory building from `registry`, with a copy of the developments
    /// registered so far. The copy is taken before the build, not during it:
    /// a development used inside this one shares the set, and locks it as it
    /// builds.
    pub(super) fn rebuilt_with(&self, registry: ModuleRegistry) -> Self {
        let registered = self.registered.lock().unwrap().clone();
        Self {
            name: self.name.clone(),
            definition: self.definition.clone(),
            registry,
            registered: Arc::new(Mutex::new(registered)),
            loaded: self.loaded.clone(),
            held_starts: self.held_starts.clone(),
            probed: self.probed.clone(),
            config_keys: self.config_keys.clone(),
        }
    }
}

impl ModuleFactory for DevelopmentFactory {
    fn type_id(&self) -> &'static str {
        "__development__"
    }

    fn config_keys(&self) -> &'static [crate::module_config::ConfigKey] {
        self.config_keys
            .get_or_init(|| replacing::config_keys(&self.definition, &self.registry))
    }

    #[allow(private_interfaces)]
    fn development(&self) -> Option<&DevelopmentFactory> {
        Some(self)
    }

    fn build_for_inspection(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        self.rebuilt_with(self.registry.for_inspection())
            .build(sample_rate, config)
    }

    fn build_for_validation(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        self.rebuilt_with(self.registry.for_validation())
            .build(sample_rate, config)
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        // An instance playing several voices builds them around itself.
        if let Some(voices) = voices::requested(&self.name, &self.definition, config)? {
            return voices::build(self, sample_rate, voices);
        }
        // A definition starting a ranged control outside its range starts
        // it within, as a configured value outside it would.
        let started = definition_starts::with_held_starts(self, sample_rate, config);
        let ((module, control_surface, inner), folded) =
            starting_values::build_started(self, sample_rate, &started)?;
        let surface = control_surface.as_ref();
        let refused = config::apply_development_config(&self.name, &started, surface, &folded)?;
        // A value passed down to a nested development that sets it aside
        // is set aside here too: said once, here, as the instance's own.
        let passed_down = |warning: &load_warnings::Warning| {
            let [module] = warning.modules.as_slice() else {
                return false;
            };
            (self.definition.controls.iter()).any(|alias| {
                alias.module == *module
                    && warning.refused.as_deref() == Some(alias.control.as_str())
                    && (refused.iter()).any(|own| own.refused.as_deref() == Some(&alias.name))
            })
        };
        if self.registry.builds_live() {
            let inner: Vec<_> = inner.into_iter().filter(|w| !passed_down(w)).collect();
            inner
                .into_iter()
                .chain(refused)
                .for_each(load_warnings::warn);
        }
        #[cfg(debug_assertions)]
        if let Some(controls) = &module.controls {
            let keys = self.config_keys();
            let modules = &module.graph.modules;
            replacing::check_rewrites(
                &self.definition,
                &self.name,
                keys,
                config,
                controls,
                modules,
            );
        }

        let mut built = ModuleBuildResult {
            module: GraphModule::Module(Box::new(module)),
            handles: Vec::<(String, Arc<dyn Any + Send + Sync>)>::new(),
            control_surface: Some(control_surface),
            sink: None,
        };
        super::carry::mark_inner(&mut built, self);
        Ok(built)
    }
}
