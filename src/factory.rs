//! How a module type is built from its config.

use crate::control_request::{ControlCells, ControlTable, RtValue};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{ConfigError, ConfigKey, ConfigKind, ConfigReader};
use crate::{ControlSurface, Module, SinkModule};
use std::any::Any;
use std::sync::Arc;

/// Factory for constructing module instances from configuration.
///
/// Each module type provides its own factory implementation. Factories are
/// registered with a [`ModuleRegistry`](crate::ModuleRegistry) for lookup by type name.
///
/// # Example
///
/// ```
/// use fugue::factory::{ModuleBuildResult, ModuleFactory};
/// use fugue::modules::Mixer;
///
/// struct PairMixerFactory;
///
/// impl ModuleFactory for PairMixerFactory {
///     fn type_id(&self) -> &'static str {
///         "pair_mixer"
///     }
///
///     fn build(
///         &self,
///         _sample_rate: u32,
///         _config: &serde_json::Value,
///     ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
///         Ok(ModuleBuildResult::module(Mixer::new(2)))
///     }
/// }
///
/// let mut registry = fugue::ModuleRegistry::new();
/// registry.register(PairMixerFactory);
/// assert!(registry.build("pair_mixer", 48_000, &serde_json::json!({})).is_ok());
/// ```
pub trait ModuleFactory: Send + Sync + 'static {
    /// Returns the type identifier for this module type.
    ///
    /// This must match the "type" field in invention JSON files.
    /// Examples: "clock", "oscillator", "adsr", "vca", "melody"
    fn type_id(&self) -> &'static str;

    /// Builds a module instance from configuration.
    ///
    /// # Arguments
    ///
    /// * `sample_rate` - The audio sample rate in Hz
    /// * `config` - Module-specific configuration as JSON
    ///
    /// # Returns
    ///
    /// A `ModuleBuildResult` containing the module instance and any runtime handles.
    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>>;

    /// Constructs a temporary instance for metadata inspection on the control
    /// thread. It must not write files, start workers, or activate outputs.
    /// Factories with such build-time effects must override this method with a
    /// metadata-only implementation or return an explicit error. Asset reads
    /// and ordinary in-memory construction are permitted.
    fn build_for_inspection(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        self.build(sample_rate, config)
    }

    /// The development this factory builds, when it is one: what a
    /// nested build inherits from where its development is used, read
    /// without building it. `None` by default.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn development(&self) -> Option<&crate::invention::development::DevelopmentFactory> {
        None
    }

    /// Constructs a throwaway instance on the control thread that checks
    /// `config` builds, then is dropped without processing audio. Like
    /// inspection, it must not write files, open streams, or activate
    /// outputs, so checking a document never disturbs the one playing (a
    /// recording at the same path, say). Unlike inspection, it may run what
    /// a live build runs otherwise. The default is
    /// [`Self::build_for_inspection`]; a factory whose inspection refuses
    /// what a live build accepts overrides it.
    fn build_for_validation(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        self.build_for_inspection(sample_rate, config)
    }

    /// Constructs a throwaway instance only its controls are read from (a
    /// development asking what an alias declares and starts at), so it
    /// need not load what it would play. The default is
    /// [`Self::build_for_validation`]; a factory whose build loads
    /// recordings overrides it to skip them.
    fn build_for_probe(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        self.build_for_validation(sample_rate, config)
    }

    /// Returns true if this factory produces sink modules.
    ///
    /// Sink modules are final destinations in the signal chain (e.g., audio output,
    /// file writer, network streamer). They drive pull-based processing and their
    /// outputs are collected for external destinations.
    ///
    /// Default is `false`. Override to return `true` for sink module factories.
    fn is_sink(&self) -> bool {
        false
    }

    /// The labels the type declares for itself and its ports (see
    /// [`TypeLabels`](crate::TypeLabels)); none by default, so every name
    /// is tidied.
    fn labels(&self) -> crate::TypeLabels {
        crate::TypeLabels::NONE
    }

    /// What each of the type's ports carries (see
    /// [`PortDescriptions`](crate::PortDescriptions)); none by default.
    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions::NONE
    }

    /// How the notes this type stores in the document map to notes (see
    /// [`StoredNotes`](crate::StoredNotes)), for editors; none by default,
    /// as for a type that makes its notes as it plays.
    fn stored_notes(&self) -> Option<crate::StoredNotes> {
        None
    }

    /// Returns input ports for type discovery when constructing the module
    /// requires side effects or mandatory config.
    fn input_ports(&self) -> Option<&'static [&'static str]> {
        None
    }

    /// Returns output ports for type discovery when constructing the module
    /// requires side effects or mandatory config.
    fn output_ports(&self) -> Option<&'static [&'static str]> {
        None
    }

    /// Every key this type's config reads, other than its control keys:
    /// numeric keys read through
    /// [`ConfigReader`](crate::module_config::ConfigReader), each declared
    /// once as a [`ConfigKey`] constant and read through it, and its text,
    /// boolean and structured keys. An indexed family the type takes at any
    /// index, whatever its current count, is declared once as `stem.N`.
    ///
    /// Config is closed: [`ModuleRegistry::build`](crate::ModuleRegistry::build)
    /// refuses a key that is neither listed here nor one of the module's
    /// controls. The registry-wide config test builds each declared numeric
    /// key from its alternative spellings (`72.0` for an integer, `1e39` for
    /// a float). Keys applied through a module's controls
    /// (`apply_control_keys`) need not be listed. Default is none.
    fn config_keys(&self) -> &'static [ConfigKey] {
        &[]
    }

    /// The control writes a reload makes to a module of this type it keeps
    /// running, given the module's new config (a clock's `reset` when its
    /// config sets `reset_on_reload`). Written right after the reload
    /// publishes, as a config change expressed as controls is. Default is
    /// none.
    fn writes_on_reload(
        &self,
        _config: &serde_json::Value,
    ) -> Vec<(&'static str, crate::ControlValue)> {
        Vec::new()
    }

    /// Config keys only a reload reads (a clock's `reset_on_reload`): a
    /// change to one never rebuilds a running module, it is just kept in
    /// its config. Default is none.
    fn reload_keys(&self) -> &'static [&'static str] {
        &[]
    }
}

/// Applies the entries of `config` whose keys `selects` picks to `surface`
/// through its setter, as the module's initial values.
///
/// A module's config must accept each of its controls' keys with the
/// control's value: an authored control write records the value into the
/// config under the control's key (see `authored_document::write_control`),
/// and the document must rebuild to the sound that was written. A factory
/// calls this for the control keys its config does not otherwise read,
/// right after making its controls and before making the module, so the
/// module starts from these values; a control key wins over the config key
/// it overlaps, since it records a later write. Unindexed keys (a count) are
/// applied before indexed ones (`degree.3`) so a count sizes what follows.
/// A number that is not finite as an `f32` (`1e39`), or text a number
/// control coerces to one (`"NaN"`, `"inf"`), is refused with
/// `config '{key}' expects a finite number, got {value}`, as a live control
/// write is.
pub(crate) fn apply_control_keys(
    surface: &dyn crate::ControlSurface,
    config: &serde_json::Value,
    selects: impl Fn(&str) -> bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(entries) = config.as_object() else {
        return Ok(());
    };
    let mut keys: Vec<&String> = entries.keys().filter(|key| selects(key)).collect();
    keys.sort_by_key(|key| key.contains('.'));
    for key in keys {
        let value = match &entries[key.as_str()] {
            serde_json::Value::Number(number) => {
                let json = &entries[key.as_str()];
                crate::module_config::finite_f32(json)
                    .map_err(|refusal| format!("config '{key}' {refusal}"))?;
                crate::traits::exact_number::json_number(number)
            }
            serde_json::Value::Bool(flag) => crate::ControlValue::Bool(*flag),
            serde_json::Value::String(text) => crate::ControlValue::String(text.clone()),
            _ => return Err(format!("config '{key}' must be a number, boolean or text").into()),
        };
        let value = surface.coerce_value(key, value);
        // Text coerced to a number control ("NaN", "inf", "1e39") must
        // meet the same finite check a JSON number does.
        if let crate::ControlValue::Number(number) = value {
            if !number.is_finite() {
                let raw = &entries[key.as_str()];
                return Err(format!("config '{key}' expects a finite number, got {raw}").into());
            }
        }
        surface
            .set_control(key, value)
            .map_err(|error| format!("config '{key}': {error}"))?;
    }
    Ok(())
}

/// Builds a module whose controls `table` declares, each starting at the
/// value `config` holds under its key, or at its default. `make` is given the
/// cells that hold them. A key that is no control is left to the registry,
/// which refuses it by name unless the factory declares it.
pub(crate) fn build_declared<M: Module + 'static>(
    table: &ControlTable,
    config: &serde_json::Value,
    make: impl FnOnce(Arc<ControlCells>) -> M,
) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
    let cells = Arc::new(ControlCells::new(table.defaults()));
    let surface = DeclaredSurface::new(table.clone(), cells.clone());
    apply_control_keys(&surface, config, |key| table.resolve(key).is_some())?;
    Ok(ModuleBuildResult::module(make(cells)).with_controls(surface))
}

/// The cells of a module whose controls `table` declares, and the surface over
/// them, for a type that reads its number controls as [`ConfigReader::float`]
/// does (`null` is absent, text is refused). Each float key among `keys` starts
/// the control of its name at the value the config holds; every other control
/// starts at its default.
///
/// # Panics
///
/// If a float key names no control.
pub(crate) fn start_floats(
    table: &ControlTable,
    reader: &ConfigReader,
    keys: &[ConfigKey],
) -> Result<(Arc<ControlCells>, DeclaredSurface), ConfigError> {
    let cells = Arc::new(ControlCells::new(table.defaults()));
    for key in keys.iter().filter(|key| key.kind == ConfigKind::Float) {
        let control = table.resolve(key.key).expect("a float key names a control");
        if let Some(value) = reader.float(key)? {
            cells.publish(control, RtValue::F32(value));
        }
    }
    let surface = DeclaredSurface::new(table.clone(), cells.clone());
    Ok((cells, surface))
}

/// Owned module storage used by the signal graph.
pub enum GraphModule {
    /// A module whose outputs only other modules hear.
    Module(Box<dyn Module + Send>),
    /// A module whose [`SinkModule::sink_block`] joins the master output.
    Sink(Box<dyn SinkModule + Send>),
}

impl GraphModule {
    /// The module, whichever kind it is.
    pub fn module(&self) -> &dyn Module {
        match self {
            Self::Module(module) => module.as_ref(),
            Self::Sink(module) => module.as_ref(),
        }
    }

    /// The module, whichever kind it is, to change or run.
    pub fn module_mut(&mut self) -> &mut dyn Module {
        match self {
            Self::Module(module) => module.as_mut(),
            Self::Sink(module) => module.as_mut(),
        }
    }

    /// Stereo output blocks for a sink module, valid for `[..frames]` after
    /// [`Module::process`]. Returns `None` for non-sink modules.
    pub fn sink_block(&self) -> Option<(&[f32], &[f32])> {
        match self {
            Self::Module(_) => None,
            Self::Sink(module) => Some(module.sink_block()),
        }
    }

    /// Non-finite samples a sink has replaced with silence (see
    /// [`SinkModule::non_finite_samples`]); zero for non-sink modules.
    pub fn non_finite_samples(&self) -> u64 {
        match self {
            Self::Module(_) => 0,
            Self::Sink(module) => module.non_finite_samples(),
        }
    }
}

/// Result of building a module from a factory.
///
/// Contains both the module instance and any handles for runtime control.
pub struct ModuleBuildResult {
    /// The constructed module instance.
    pub module: GraphModule,

    /// Named handles for runtime control.
    ///
    /// Each handle is a `(name, value)` pair where:
    /// - `name` is the handle name (e.g., "tempo", "params")
    /// - `value` is a type-erased handle that users can downcast
    ///
    /// These will be combined with the module ID to form flat keys
    /// like "clock.tempo" or "melody1.params".
    pub handles: Vec<(String, Arc<dyn Any + Send + Sync>)>,

    /// Shared typed control surface for runtime control, if the module exposes one.
    pub control_surface: Option<Arc<dyn ControlSurface + Send + Sync>>,

    /// Whether this module is a sink.
    ///
    /// Sink modules are represented by [`GraphModule::Sink`] so the signal graph
    /// can process and collect output from the same owned object without locks.
    pub sink: Option<()>,
}

impl ModuleBuildResult {
    /// A module only other modules hear, with no handles and no controls.
    pub fn module(module: impl Module + 'static) -> Self {
        Self {
            module: GraphModule::Module(Box::new(module)),
            handles: Vec::new(),
            control_surface: None,
            sink: None,
        }
    }

    /// A sink, with no handles and no controls.
    pub fn sink(sink: impl SinkModule + 'static) -> Self {
        Self {
            module: GraphModule::Sink(Box::new(sink)),
            handles: Vec::new(),
            control_surface: None,
            sink: Some(()),
        }
    }

    /// Exposes the module's controls through `surface`.
    pub fn with_controls(mut self, surface: impl ControlSurface + 'static) -> Self {
        self.control_surface = Some(Arc::new(surface));
        self
    }

    /// Adds `handle`, which this wraps in an `Arc`, under `name`, for clients to
    /// downcast to its own type (see [`Self::handles`]).
    pub fn with_handle(mut self, name: &str, handle: impl Any + Send + Sync) -> Self {
        self.handles.push((name.to_string(), Arc::new(handle)));
        self
    }
}

/// Inert representation of a sink whose ports are independent of config.
/// Only inspection builds may use it; it never activates an output backend.
pub(crate) fn inspection_sink(
    inputs: &'static [&'static str],
    outputs: &'static [&'static str],
) -> ModuleBuildResult {
    ModuleBuildResult {
        sink: Some(()),
        ..ModuleBuildResult::module(InspectionSink { inputs, outputs })
    }
}

struct InspectionSink {
    inputs: &'static [&'static str],
    outputs: &'static [&'static str],
}

impl Module for InspectionSink {
    fn name(&self) -> &str {
        "inspection sink"
    }
    fn inputs(&self) -> &[&str] {
        self.inputs
    }
    fn outputs(&self) -> &[&str] {
        self.outputs
    }
    fn process(&mut self, _: usize) -> bool {
        panic!("inspection modules cannot process audio")
    }
    fn input_block_mut(&mut self, _: usize) -> &mut [f32] {
        panic!("inspection modules cannot process audio")
    }
    fn output_block(&self, _: usize) -> &[f32] {
        panic!("inspection modules cannot process audio")
    }
    fn set_input(&mut self, _: &str, _: f32) -> Result<(), String> {
        Err("inspection only".into())
    }
    fn get_output(&self, _: &str) -> Result<f32, String> {
        Err("inspection only".into())
    }
}
