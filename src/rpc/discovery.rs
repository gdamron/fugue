//! Bounded discovery of registered module types and configured instances.

use super::{RpcError, RpcErrorCode, RuntimeModuleSnapshot};
use crate::{ControlMeta, ControlValue, ModuleRegistry};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Version of module discovery responses, independent of the transport envelope.
pub const MODULE_DISCOVERY_SCHEMA_VERSION: u32 = 1;
/// Maximum number of exact type names accepted in a discovery filter.
pub const MAX_DISCOVERY_TYPES: usize = 64;
/// Maximum serialized discovery payload size; callers must narrow oversized queries.
pub const MAX_DISCOVERY_RESPONSE_BYTES: usize = 65_536;

/// Registry used to answer a discovery request.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RegistryScope {
    /// No invention is loaded; only built-in factories are available.
    Builtins,
    /// The loaded invention's registry, including its registered developments.
    Running,
}

/// Terse discovery response. Listing names never constructs module instances.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ModuleTypeIndex {
    /// Version of this response's shape and semantics.
    pub schema_version: u32,
    /// Whether the names came from the built-in or loaded registry.
    pub registry_scope: RegistryScope,
    /// Unique registered names in lexicographic order.
    pub types: Vec<String>,
}

impl ModuleTypeIndex {
    /// Lists all registered names, or an exact filter. Empty filters are rejected;
    /// duplicates are deduplicated and unknown names fail the entire request.
    pub fn from_registry(
        registry: &ModuleRegistry,
        scope: RegistryScope,
        types: Option<&[String]>,
    ) -> Result<Self, RpcError> {
        let mut names = match types {
            Some(types) => {
                if types.is_empty() || types.len() > MAX_DISCOVERY_TYPES {
                    return Err(RpcError::new(
                        RpcErrorCode::InvalidRequest,
                        format!(
                            "types must contain between 1 and {MAX_DISCOVERY_TYPES} exact names"
                        ),
                    ));
                }
                for name in types {
                    validate_name(name)?;
                }
                types.to_vec()
            }
            None => registry.types().map(str::to_owned).collect(),
        };
        names.sort();
        names.dedup();
        for name in &names {
            if !registry.has_type(name) {
                return Err(RpcError::new(
                    RpcErrorCode::UnknownModuleType,
                    format!("unknown module type: {name}"),
                ));
            }
        }
        let index = Self {
            schema_version: MODULE_DISCOVERY_SCHEMA_VERSION,
            registry_scope: scope,
            types: names,
        };
        check_discovery_size(&index)?;
        Ok(index)
    }
}

/// Refuses an oversized discovery payload without returning a truncated success.
pub fn check_discovery_size(value: &impl Serialize) -> Result<(), RpcError> {
    if !fits(value, MAX_DISCOVERY_RESPONSE_BYTES)? {
        return Err(RpcError::new(
            RpcErrorCode::ResponseTooLarge,
            format!(
                "discovery response exceeds {MAX_DISCOVERY_RESPONSE_BYTES} bytes; narrow the types filter or inspect one module"
            ),
        ));
    }
    Ok(())
}

/// Whether `value` as JSON takes at most `limit` bytes.
fn fits(value: &impl Serialize, limit: usize) -> Result<bool, RpcError> {
    crate::json_size::fits(value, limit)
        .map_err(|error| RpcError::new(RpcErrorCode::Internal, error.to_string()))
}

/// Requested catalog detail. Full details describe each type's default config.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TypeDetail {
    /// Names only, without constructing any modules.
    #[default]
    Index,
    /// Ports and controls, or an explicit per-type inspection error.
    Full,
}

/// Parameters shared by MCP and daemon type discovery.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ModuleTypeQuery {
    /// Optional exact names (1–64); unknown names fail the request. Omit for all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub types: Option<Vec<String>>,
    /// Defaults to index; request full explicitly for default-config metadata.
    #[serde(default)]
    pub detail: TypeDetail,
}

/// Parameters for one module inspection; exactly one of type or module_id is required.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DescribeModuleQuery {
    /// Registered type name. Omit when selecting a running module_id.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub module_type: Option<String>,
    /// Existing running instance ID; reads actual ports and controls without rebuilding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_id: Option<String>,
    /// Type-specific config with creation's defaults/validation. Omit or null for defaults.
    /// Not accepted with module_id. Maximum serialized size: 16 KiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<serde_json::Value>,
}

impl DescribeModuleQuery {
    /// Validates selectors and input bounds before any construction or lookup.
    pub fn validate(&self) -> Result<(), RpcError> {
        if self.module_type.is_some() == self.module_id.is_some()
            || (self.module_id.is_some() && self.config.is_some())
        {
            return Err(RpcError::new(
                RpcErrorCode::InvalidRequest,
                "pass either type (with optional config) or module_id, exclusively",
            ));
        }
        validate_name(
            self.module_type
                .as_ref()
                .or(self.module_id.as_ref())
                .unwrap(),
        )?;
        if let Some(config) = &self.config {
            if !fits(config, 16_384)? {
                return Err(RpcError::new(
                    RpcErrorCode::InvalidRequest,
                    "config exceeds 16384 bytes",
                ));
            }
        }
        Ok(())
    }
}

fn validate_name(name: &str) -> Result<(), RpcError> {
    if name.is_empty() || name.len() > 256 {
        return Err(RpcError::new(
            RpcErrorCode::InvalidRequest,
            "type names and module IDs must contain 1–256 UTF-8 bytes",
        ));
    }
    Ok(())
}

/// Provenance of metadata; defaults never stand in for a configured instance.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MetadataSource {
    /// No config was supplied; the factory's defaults were inspected.
    TypeDefaults,
    /// The supplied config was used for a temporary read-only instance.
    SuppliedConfig,
    /// Metadata and values were read from the existing running instance.
    RunningInstance,
}

/// Actual ports and control metadata from a successfully built module.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ModuleTypeInfo {
    /// Registry name of the module type.
    pub type_name: String,
    /// Input ports in the module's declared order.
    pub inputs: Vec<String>,
    /// Output ports in the module's declared order.
    pub outputs: Vec<String>,
    /// Control descriptions and declared defaults, in key order.
    pub controls: Vec<ControlMeta>,
    /// Whether the registered factory produces a sink.
    pub is_sink: bool,
    /// What the type is called, when it declares a label that says more
    /// than [`tidy_key`](crate::tidy_key) of its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Labels of input ports, by port, each only where it says more than
    /// the tidied port name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input_labels: BTreeMap<String, String>,
    /// Labels of output ports, by port, as for inputs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub output_labels: BTreeMap<String, String>,
    /// What each input port carries, in a line, by port, where the type
    /// declares it (see [`PortDescriptions`](crate::PortDescriptions)).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input_descriptions: BTreeMap<String, String>,
    /// What each output port carries, as for inputs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub output_descriptions: BTreeMap<String, String>,
    /// How the notes the type stores map to notes, when it stores any; an
    /// editor edits a pattern through this, never by type name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_notes: Option<Box<crate::StoredNotes>>,
}

impl ModuleTypeInfo {
    /// Takes the labels `labels` declares for the type and for the ports
    /// it has, each only where it says more than the tidied name, and the
    /// descriptions `described` declares for the ports it has.
    fn labeled(mut self, labels: crate::TypeLabels, described: crate::PortDescriptions) -> Self {
        use crate::traits::labels::{listed_label, listed_labels};
        let ports = |declared: &[(&str, &str)], names: &[String]| {
            let mut listed = listed_labels(declared);
            listed.retain(|port, _| names.contains(port));
            listed
        };
        self.label = listed_label(&self.type_name, labels.module);
        self.input_labels = ports(labels.inputs, &self.inputs);
        self.output_labels = ports(labels.outputs, &self.outputs);
        let descriptions = |declared: &[(&str, &str)], names: &[String]| {
            (declared.iter())
                .filter(|(port, _)| names.iter().any(|name| name == port))
                .map(|(port, text)| (port.to_string(), text.to_string()))
                .collect()
        };
        self.input_descriptions = descriptions(described.inputs, &self.inputs);
        self.output_descriptions = descriptions(described.outputs, &self.outputs);
        self
    }
}

/// One full catalog entry. Failures carry no fabricated port/control arrays.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ModuleTypeDetail {
    /// Default config could be inspected successfully.
    Available {
        #[serde(flatten)]
        info: ModuleTypeInfo,
    },
    /// Default config could not be inspected; try a supplied config or running instance.
    Unavailable { type_name: String, error: RpcError },
}

/// Bounded type catalog, with optional explicit full detail.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ModuleTypeList {
    /// Compact names and registry provenance.
    #[serde(flatten)]
    pub index: ModuleTypeIndex,
    /// Present only for full detail: these are type defaults, not live instances.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata_source: Option<MetadataSource>,
    /// Sample rate used for full inspection, omitted for a name-only index.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    /// Per-type metadata or errors in the same order as types. Omitted for index.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Vec<ModuleTypeDetail>>,
}

impl ModuleTypeList {
    /// Queries the current registry without caching across reloads.
    pub fn from_registry(
        registry: &ModuleRegistry,
        sample_rate: u32,
        scope: RegistryScope,
        query: &ModuleTypeQuery,
    ) -> Result<Self, RpcError> {
        let index = ModuleTypeIndex::from_registry(registry, scope, query.types.as_deref())?;
        let full = query.detail == TypeDetail::Full;
        if full && index.types.len() > MAX_DISCOVERY_TYPES {
            return Err(RpcError::new(
                RpcErrorCode::ResponseTooLarge,
                "full discovery is limited to 64 types; narrow the types filter",
            ));
        }
        let mut response = Self {
            index,
            metadata_source: full.then_some(MetadataSource::TypeDefaults),
            sample_rate: full.then_some(sample_rate),
            details: full.then(Vec::new),
        };
        if full {
            for name in response.index.types.clone() {
                // A catalog lists each type's controls as declared, large
                // defaults and all; only a description leaves values out. A
                // type too large to list whole is unavailable, as before.
                let query = DescribeModuleQuery {
                    module_type: Some(name.clone()),
                    ..Default::default()
                };
                let described = ModuleDescription::inspected(registry, sample_rate, scope, &query)
                    .and_then(|description| {
                        check_discovery_size(&description)?;
                        Ok(description)
                    });
                let entry = match described {
                    Ok(description) => ModuleTypeDetail::Available {
                        info: description.info,
                    },
                    Err(error) => ModuleTypeDetail::Unavailable {
                        type_name: name,
                        error,
                    },
                };
                response.details.as_mut().unwrap().push(entry);
                check_discovery_size(&response)?;
            }
        }
        Ok(response)
    }
}

/// Detailed inspection of one module, including initial or current control
/// values. A value larger than
/// [`MAX_DESCRIBED_VALUE_BYTES`](super::MAX_DESCRIBED_VALUE_BYTES) is left
/// out of `control_values` and of its control's listed `default`, and named
/// in `values_omitted` (see `DISCOVERY.md`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ModuleDescription {
    /// Discovery response schema version.
    pub schema_version: u32,
    /// Registry used for the lookup.
    pub registry_scope: RegistryScope,
    /// Type defaults, supplied config, or an existing running instance.
    pub metadata_source: MetadataSource,
    /// Sample rate used by the inspected instance.
    pub sample_rate: u32,
    /// Present only for a running instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module_id: Option<String>,
    /// What the piece calls a running instance, when it names it; commands
    /// still address it by `module_id`. `label` is its type's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Ports and declared control metadata.
    #[serde(flatten)]
    pub info: ModuleTypeInfo,
    /// Initial values for supplied config/defaults; current values for a running instance.
    pub control_values: BTreeMap<String, ControlValue>,
    /// The values left out of `control_values` and of their control's
    /// listed `default` for their size, by control; read one through
    /// `get_control`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values_omitted: BTreeMap<String, super::OmittedValue>,
    /// For a running instance in an invention with a clock: the clock a
    /// request timed in beats on it counts on when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<crate::TimelineContext>,
}

impl ModuleDescription {
    /// Inspects a supplied config or defaults without activating output backends.
    /// Factory validation/defaults apply; external output readiness is not tested.
    pub fn from_registry(
        registry: &ModuleRegistry,
        sample_rate: u32,
        scope: RegistryScope,
        query: &DescribeModuleQuery,
    ) -> Result<Self, RpcError> {
        Self::inspected(registry, sample_rate, scope, query)?.leaving_out_large_values()
    }

    /// [`Self::from_registry`] with every value kept.
    fn inspected(
        registry: &ModuleRegistry,
        sample_rate: u32,
        scope: RegistryScope,
        query: &DescribeModuleQuery,
    ) -> Result<Self, RpcError> {
        query.validate()?;
        let name = query.module_type.as_ref().ok_or_else(|| {
            RpcError::new(
                RpcErrorCode::UnknownModule,
                "no running invention; module_id inspection requires a loaded invention",
            )
        })?;
        if !registry.has_type(name) {
            return Err(RpcError::new(
                RpcErrorCode::UnknownModuleType,
                format!("unknown module type: {name}"),
            ));
        }
        let config = query.config.as_ref().unwrap_or(&serde_json::Value::Null);
        let built = registry
            .for_inspection()
            .build(name, sample_rate, config)
            .map_err(|error| {
                let message = error.to_string();
                if message.len() > MAX_DISCOVERY_RESPONSE_BYTES / 2 {
                    RpcError::new(
                        RpcErrorCode::ResponseTooLarge,
                        "module inspection error exceeds response limit",
                    )
                } else {
                    RpcError::new(RpcErrorCode::ModuleBuildFailed, message)
                }
            })?;
        let module = built.module.module();
        let mut controls = built
            .control_surface
            .as_ref()
            .map(|s| s.controls())
            .unwrap_or_default();
        controls.sort_by(|a, b| a.key.cmp(&b.key));
        let mut control_values = BTreeMap::new();
        if let Some(surface) = &built.control_surface {
            for control in &controls {
                if let Ok(value) = surface.get_control(&control.key) {
                    control_values.insert(control.key.clone(), value);
                }
            }
        }
        let response = Self {
            schema_version: MODULE_DISCOVERY_SCHEMA_VERSION,
            registry_scope: scope,
            metadata_source: if config.is_null() {
                MetadataSource::TypeDefaults
            } else {
                MetadataSource::SuppliedConfig
            },
            sample_rate,
            module_id: None,
            name: None,
            info: ModuleTypeInfo {
                type_name: name.clone(),
                inputs: module.inputs().iter().map(|p| p.to_string()).collect(),
                outputs: module.outputs().iter().map(|p| p.to_string()).collect(),
                controls,
                is_sink: registry.is_sink(name),
                label: None,
                input_labels: BTreeMap::new(),
                output_labels: BTreeMap::new(),
                input_descriptions: BTreeMap::new(),
                output_descriptions: BTreeMap::new(),
                stored_notes: registry.stored_notes(name).map(Box::new),
            }
            .labeled(registry.labels(name), registry.port_descriptions(name)),
            control_values,
            values_omitted: BTreeMap::new(),
            timeline: None,
        };
        Ok(response)
    }

    /// Uses the captured live instance metadata, without rebuilding its type.
    pub(crate) fn from_snapshot(
        snapshot: RuntimeModuleSnapshot,
        sample_rate: u32,
        registry: &ModuleRegistry,
    ) -> Result<Self, RpcError> {
        let type_name = snapshot.info.module_type;
        let is_sink = registry.is_sink(&type_name);
        let labels = registry.labels(&type_name);
        let described = registry.port_descriptions(&type_name);
        let stored_notes = registry.stored_notes(&type_name).map(Box::new);
        let control_values = snapshot
            .controls
            .iter()
            .filter_map(|c| c.value.clone().map(|value| (c.meta.key.clone(), value)))
            .collect();
        let mut controls: Vec<_> = snapshot.controls.into_iter().map(|c| c.meta).collect();
        controls.sort_by(|a, b| a.key.cmp(&b.key));
        let response = Self {
            schema_version: MODULE_DISCOVERY_SCHEMA_VERSION,
            registry_scope: RegistryScope::Running,
            metadata_source: MetadataSource::RunningInstance,
            sample_rate,
            module_id: Some(snapshot.info.id),
            name: None,
            info: ModuleTypeInfo {
                type_name,
                inputs: snapshot.ports.inputs,
                outputs: snapshot.ports.outputs,
                controls,
                is_sink,
                label: None,
                input_labels: BTreeMap::new(),
                output_labels: BTreeMap::new(),
                input_descriptions: BTreeMap::new(),
                output_descriptions: BTreeMap::new(),
                stored_notes,
            }
            .labeled(labels, described),
            control_values,
            values_omitted: BTreeMap::new(),
            timeline: snapshot.timeline,
        };
        response.leaving_out_large_values()
    }
}

#[cfg(test)]
mod stored_notes_tests;
#[cfg(test)]
mod tests;
