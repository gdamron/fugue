//! Module types, looked up by name.

use crate::control_request::Writer;
use crate::factory::{ModuleBuildResult, ModuleFactory};
use crate::invention::load_warnings;
use std::collections::HashMap;
use std::sync::Arc;

mod replacing;

pub(crate) use replacing::ReplacingKeys;

/// Registry of module factories for lookup by type name.
///
/// The registry maps type identifiers (strings like "clock", "oscillator")
/// to factory implementations that can construct modules from configuration.
///
/// [`ModuleRegistry::default`] holds every built-in type, and
/// [`types`](Self::types) lists what one holds.
///
/// ```
/// use fugue::ModuleRegistry;
///
/// let registry = ModuleRegistry::default();
/// assert!(registry.has_type("oscillator"));
/// assert!(ModuleRegistry::new().types().next().is_none());
/// ```
#[derive(Clone)]
pub struct ModuleRegistry {
    factories: HashMap<String, Arc<dyn ModuleFactory>>,
    mode: BuildMode,
}

/// Which of a factory's build methods [`ModuleRegistry::build`] calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BuildMode {
    /// [`ModuleFactory::build`]: an instance that may run.
    Live,
    /// [`ModuleFactory::build_for_inspection`].
    Inspection,
    /// [`ModuleFactory::build_for_validation`].
    Validation,
}

impl ModuleRegistry {
    /// Creates an empty registry with no factories registered.
    pub fn new() -> Self {
        Self {
            factories: HashMap::new(),
            mode: BuildMode::Live,
        }
    }

    /// Registers a module factory.
    ///
    /// The factory's `type_id()` is used as the key for lookup.
    /// If a factory with the same type_id already exists, it will be replaced.
    pub fn register<F: ModuleFactory>(&mut self, factory: F) {
        self.factories
            .insert(factory.type_id().to_string(), Arc::new(factory));
    }

    /// Registers a boxed factory with a runtime-provided type id.
    pub fn register_boxed(&mut self, type_id: impl Into<String>, factory: Arc<dyn ModuleFactory>) {
        self.factories.insert(type_id.into(), factory);
    }

    /// Builds a module by type name.
    ///
    /// # Arguments
    ///
    /// * `type_id` - The module type (e.g., "clock", "oscillator")
    /// * `sample_rate` - The audio sample rate in Hz
    /// * `config` - Module-specific configuration as JSON
    ///
    /// # Errors
    ///
    /// Returns an error if the type_id is not registered or if the factory
    /// fails to build the module.
    ///
    /// Config is closed: a key that is neither one of the factory's
    /// [`config_keys`](ModuleFactory::config_keys) nor one of the built
    /// module's controls is refused, naming the type and the key. A sink's
    /// undeclared keys are refused before it is built, since a live sink
    /// build may open a file or a stream.
    pub fn build(
        &self,
        type_id: &str,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let build = || self.build_reporting(type_id, sample_rate, config);
        match self.builds_live() {
            true => build(),
            // Thrown away: the build that plays reports what it set aside.
            false => load_warnings::collected(build).0,
        }
    }

    /// [`Self::build`], but one that is thrown away also reports what it set
    /// aside (see [`load_warnings`]).
    pub(crate) fn build_reporting(
        &self,
        type_id: &str,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let factory = self
            .factories
            .get(type_id)
            .ok_or_else(|| format!("Unknown module type: {}", type_id))?;
        let declared = factory.config_keys();
        // A development instance also takes how many voices of it play,
        // which its factory reads and refuses itself.
        let reserved = |key: &str| {
            factory.development().is_some()
                && crate::invention::development::voices::RESERVED.contains(&key)
        };
        let undeclared: Vec<&String> = match config.as_object() {
            Some(entries) => entries
                .keys()
                .filter(|key| declared.iter().all(|d| !declares(d.key, key)))
                .filter(|key| !reserved(key))
                .collect(),
            _ => Vec::new(),
        };
        if factory.is_sink() {
            if let Some(key) = undeclared.first() {
                return Err(unknown_config_key(type_id, key, declared, &[]).into());
            }
        }
        let built = match self.mode {
            BuildMode::Live => factory.build(sample_rate, config),
            BuildMode::Inspection => factory.build_for_inspection(sample_rate, config),
            BuildMode::Validation => factory.build_for_validation(sample_rate, config),
        }?;
        #[cfg(debug_assertions)]
        replacing::check_rewrites(type_id, declared, config, &built);
        if !undeclared.is_empty() {
            let controls = built
                .control_surface
                .as_ref()
                .map(|surface| surface.controls())
                .unwrap_or_default();
            // An indexed key past the family's current count (`degree.6`
            // written before the count shrank) is still the family's.
            let is_control = |key: &str| {
                let family = indexed_stem(key);
                controls.iter().any(|meta| {
                    meta.key == key || (family.is_some() && indexed_stem(&meta.key) == family)
                })
            };
            if let Some(key) = undeclared.into_iter().find(|key| !is_control(key)) {
                // A read-only control (telemetry) takes no config, so the
                // hint leaves it out.
                let surface = built.control_surface.as_ref();
                let writable: Vec<crate::ControlMeta> = controls
                    .into_iter()
                    .filter(|meta| {
                        surface
                            .and_then(|surface| surface.declaration(&meta.key))
                            .is_none_or(|decl| decl.decl.writer != Writer::Telemetry)
                    })
                    .collect();
                return Err(unknown_config_key(type_id, key, declared, &writable).into());
            }
        }
        Ok(built)
    }

    /// Internal registry view that preserves inspection mode through nested
    /// development builds. It must never be used to start an audio runtime.
    pub(crate) fn for_inspection(&self) -> Self {
        let mut registry = self.clone();
        registry.mode = BuildMode::Inspection;
        registry
    }

    /// Internal registry view for throwaway builds that check a document
    /// builds (an edit batch's candidate, say) and are then dropped: every
    /// build goes through [`ModuleFactory::build_for_validation`], so no
    /// output is activated. Preserved through nested development builds. It
    /// must never be used to start an audio runtime.
    pub(crate) fn for_validation(&self) -> Self {
        let mut registry = self.clone();
        registry.mode = BuildMode::Validation;
        registry
    }

    /// Whether it builds modules to play (rather than to inspect or
    /// validate, which build stand-ins and report nothing a load would).
    pub(crate) fn builds_live(&self) -> bool {
        matches!(self.mode, BuildMode::Live)
    }

    /// A throwaway instance of `type_id` at `config`, built to probe (see
    /// [`ModuleFactory::build_for_probe`]) without the checks of
    /// [`Self::build`], to ask it about its controls; `None` when it does
    /// not build.
    pub(crate) fn probe(
        &self,
        type_id: &str,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Option<ModuleBuildResult> {
        let factory = self.factories.get(type_id)?;
        factory.build_for_probe(sample_rate, config).ok()
    }

    /// Returns true if a factory is registered for the given type.
    pub fn has_type(&self, type_id: &str) -> bool {
        self.factories.contains_key(type_id)
    }

    /// The development registered as `type_id`, if it is one (see
    /// [`ModuleFactory::development`]).
    pub(crate) fn development(
        &self,
        type_id: &str,
    ) -> Option<&crate::invention::development::DevelopmentFactory> {
        self.factories.get(type_id)?.development()
    }

    /// Returns true if the given module type is a sink.
    ///
    /// Sink modules are final destinations that drive pull-based processing
    /// and collect output for external destinations (audio devices, files, etc.).
    pub fn is_sink(&self, type_id: &str) -> bool {
        self.factories
            .get(type_id)
            .map(|f| f.is_sink())
            .unwrap_or(false)
    }

    /// The labels a type declares (see [`ModuleFactory::labels`]); none for
    /// an unknown type.
    pub fn labels(&self, type_id: &str) -> crate::TypeLabels {
        (self.factories.get(type_id)).map_or(crate::TypeLabels::NONE, |f| f.labels())
    }

    /// The port descriptions a type declares (see
    /// [`ModuleFactory::port_descriptions`]); none for an unknown type.
    pub fn port_descriptions(&self, type_id: &str) -> crate::PortDescriptions {
        (self.factories.get(type_id))
            .map_or(crate::PortDescriptions::NONE, |f| f.port_descriptions())
    }

    /// The stored notes a type declares (see [`ModuleFactory::stored_notes`]);
    /// none for an unknown type.
    pub fn stored_notes(&self, type_id: &str) -> Option<crate::StoredNotes> {
        self.factories.get(type_id).and_then(|f| f.stored_notes())
    }

    /// Returns factory-declared input ports when available.
    pub fn factory_input_ports(&self, type_id: &str) -> Option<&'static [&'static str]> {
        self.factories.get(type_id).and_then(|f| f.input_ports())
    }

    /// Returns factory-declared output ports when available.
    pub fn factory_output_ports(&self, type_id: &str) -> Option<&'static [&'static str]> {
        self.factories.get(type_id).and_then(|f| f.output_ports())
    }

    /// The config keys a type declares (see
    /// [`ModuleFactory::config_keys`]); none for an unknown type.
    pub fn config_keys(&self, type_id: &str) -> &'static [crate::module_config::ConfigKey] {
        self.factories
            .get(type_id)
            .map(|f| f.config_keys())
            .unwrap_or(&[])
    }

    /// The config keys only a reload reads for `type_id` (see
    /// [`ModuleFactory::reload_keys`]); none for an unknown type.
    pub fn reload_keys(&self, type_id: &str) -> &'static [&'static str] {
        self.factories
            .get(type_id)
            .map(|f| f.reload_keys())
            .unwrap_or(&[])
    }

    /// The control writes a reload makes to a kept module of `type_id` (see
    /// [`ModuleFactory::writes_on_reload`]); none for an unknown type.
    pub fn writes_on_reload(
        &self,
        type_id: &str,
        config: &serde_json::Value,
    ) -> Vec<(&'static str, crate::ControlValue)> {
        self.factories
            .get(type_id)
            .map(|f| f.writes_on_reload(config))
            .unwrap_or_default()
    }

    /// Returns an iterator over registered type identifiers.
    pub fn types(&self) -> impl Iterator<Item = &str> + '_ {
        self.factories.keys().map(String::as_str)
    }
}

/// True when declared key `declared` names `key`: exactly, or as an indexed
/// family `stem.N` that takes every `stem.0`, `stem.1`, ….
fn declares(declared: &str, key: &str) -> bool {
    match declared.strip_suffix(".N") {
        Some(stem) => indexed_stem(key) == Some(stem),
        None => declared == key,
    }
}

/// The stem of an indexed key (`level` of `level.3`), or `None` when `key`
/// has no digit index (`osc.frequency`).
fn indexed_stem(key: &str) -> Option<&str> {
    let (stem, index) = key.split_once('.')?;
    let digits = !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit());
    digits.then_some(stem)
}

/// The refusal of config key `key`, listing the keys `type_id` takes, with
/// an indexed family of controls (`level.0`, `level.1`, …) shown once.
fn unknown_config_key(
    type_id: &str,
    key: &str,
    declared: &[crate::module_config::ConfigKey],
    controls: &[crate::ControlMeta],
) -> String {
    let mut keys: Vec<String> = declared.iter().map(|d| d.key.to_string()).collect();
    for meta in controls {
        let key = match indexed_stem(&meta.key) {
            Some(stem) => format!("{stem}.N"),
            None => meta.key.clone(),
        };
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    // How many voices play is a development instance's key alone.
    let only_developments = match key == crate::invention::development::voices::VOICE_COUNT {
        true => ": only a development instance takes it, to play that many voices of itself",
        false => "",
    };
    format!(
        "{type_id} config has no key '{key}'{only_developments}; it takes {}",
        keys.join(", ")
    )
}

impl Default for ModuleRegistry {
    /// Creates a registry with all built-in module factories.
    fn default() -> Self {
        use crate::modules::{
            AdsrFactory, AgentFactory, AudioFileSinkFactory, CellSequencerFactory, ChanceFactory,
            ClockFactory, CodeFactory, ControlSchedulerFactory, CurveFactory, DacFactory,
            DelayFactory, DivisiFactory, DriveFactory, FilterFactory, FollowerFactory,
            GainCurveFactory, GainFactory, LfoFactory, LimiterFactory, MelodyFactory,
            MemoryFactory, MixerFactory, NoiseFactory, NotePlayerFactory, OscillatorFactory,
            ReverbFactory, SampleInstrumentFactory, SampleKitFactory, SamplePlayerFactory,
            SampleSlicerFactory, StepSequencerFactory, VcaFactory,
        };

        let mut reg = Self::new();
        reg.register(AgentFactory);
        reg.register(AudioFileSinkFactory);
        reg.register(CellSequencerFactory);
        reg.register(ChanceFactory);
        reg.register(ClockFactory);
        reg.register(DivisiFactory);
        reg.register(crate::modules::DrumMapFactory);
        reg.register(CodeFactory);
        reg.register(ControlSchedulerFactory);
        reg.register(OscillatorFactory);
        reg.register(LfoFactory);
        reg.register(FilterFactory);
        reg.register(MixerFactory);
        reg.register(NoiseFactory);
        reg.register(DriveFactory);
        reg.register(LimiterFactory);
        reg.register(GainFactory);
        reg.register(FollowerFactory);
        reg.register(GainCurveFactory);
        reg.register(CurveFactory);
        reg.register(crate::modules::MacroOscillatorFactory);
        reg.register(crate::modules::ContourFactory);
        reg.register(crate::modules::ResonatorFactory);
        reg.register(crate::modules::StruckStringFactory);
        reg.register(AdsrFactory);
        reg.register(VcaFactory);
        reg.register(MelodyFactory);
        reg.register(MemoryFactory);
        reg.register(NotePlayerFactory);
        reg.register(ReverbFactory);
        reg.register(DelayFactory);
        reg.register(crate::modules::PhaserFactory);
        reg.register(crate::modules::GranularFactory);
        #[cfg(not(target_arch = "wasm32"))]
        reg.register(crate::modules::RtmpSinkFactory);
        #[cfg(not(target_arch = "wasm32"))]
        reg.register(crate::modules::YoutubeSinkFactory);
        reg.register(SampleInstrumentFactory);
        reg.register(SampleKitFactory);
        reg.register(SamplePlayerFactory);
        reg.register(SampleSlicerFactory);
        reg.register(StepSequencerFactory);
        reg.register(crate::modules::sustain::SustainFactory);
        reg.register(DacFactory);
        #[cfg(all(feature = "plugins", not(target_arch = "wasm32")))]
        reg.register(crate::WasmModuleFactory);
        reg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unknown_key_hint_shows_a_family_once_and_a_dotted_control_as_it_is() {
        let number = |key: &str| crate::ControlMeta::number(key, "");
        let controls = ["osc.frequency", "level.0", "level.1"].map(number);
        assert_eq!(
            unknown_config_key("voice", "hz", &[], &controls),
            "voice config has no key 'hz'; it takes osc.frequency, level.N"
        );
    }
}
