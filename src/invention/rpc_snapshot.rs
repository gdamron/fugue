//! Serializable snapshots of a runtime, and the invention one describes.

use crate::rpc::{
    RuntimeControlSnapshot, RuntimeFullSnapshot, RuntimeModuleSnapshot, RuntimePortInfo,
};
use crate::{Connection, ControlSurface, ControlValue, Invention, ModuleSpec, RuntimeSnapshot};
use indexmap::IndexMap;
use std::collections::HashMap;

use super::orchestration::ModulePorts;

/// A single control value to re-apply after rebuilding an invention from a snapshot.
///
/// Tuple of `(module_id, control_key, value)`.
pub type ControlOverride = (String, String, ControlValue);

impl RuntimeFullSnapshot {
    /// Reconstructs a declarative [`Invention`] of the snapshot's modules and
    /// connections. For the piece as authored, with its developments, assets
    /// and metadata, read the runtime's own document instead
    /// ([`RuntimeSnapshot::document`]).
    ///
    /// Modules are rebuilt from their stored `module_type` and `config`: the
    /// config each was built from (assets resolved), plus later authored
    /// control writes to keys it contains and reload control updates.
    /// Connections are mapped back to the file-format
    /// [`Connection`] shape (empty port strings become `None`).
    ///
    /// The result builds only when every module is of a registered type: a
    /// snapshot does not hold the developments the piece declares. Nor does
    /// the result carry current control values;
    /// [`RuntimeFullSnapshot::control_overrides`] returns them, to re-apply
    /// once it is built.
    pub fn to_invention(&self) -> Invention {
        let modules = self
            .modules
            .iter()
            .map(|module| ModuleSpec {
                id: module.info.id.clone(),
                module_type: module.info.module_type.clone(),
                name: module.info.name.clone(),
                config: module.info.config.clone(),
            })
            .collect();

        let connections = self
            .connections
            .iter()
            .map(|connection| Connection {
                from: connection.from.clone(),
                to: connection.to.clone(),
                from_port: optional_port(&connection.from_port),
                to_port: optional_port(&connection.to_port),
            })
            .collect();

        Invention {
            version: "1.0.0".to_string(),
            minimum_core_version: None,
            layout: Default::default(),
            main_clock: None,
            shown_controls: Vec::new(),
            keywords: Vec::new(),
            title: None,
            description: None,
            developments: Vec::new(),
            assets: std::collections::BTreeMap::new(),
            modules,
            connections,
            inputs: Vec::new(),
            outputs: Vec::new(),
            controls: Vec::new(),
            source_path: None,
        }
    }

    /// Collects the current control values to re-apply after a rebuild.
    ///
    /// Only controls whose value is known (`Some`) are included; modules expose
    /// their live value via [`ControlSurface::get_control`], so this captures any
    /// runtime mutations that diverged from the build-time config.
    pub fn control_overrides(&self) -> Vec<ControlOverride> {
        self.modules
            .iter()
            .flat_map(|module| {
                let module_id = module.info.id.clone();
                module.controls.iter().filter_map(move |control| {
                    control
                        .value
                        .clone()
                        .map(|value| (module_id.clone(), control.meta.key.clone(), value))
                })
            })
            .collect()
    }
}

/// Maps a runtime port string to the file-format optional port: empty means
/// "default/unnamed port", which the format represents as `None`.
fn optional_port(port: &str) -> Option<String> {
    if port.is_empty() {
        None
    } else {
        Some(port.to_string())
    }
}

impl RuntimeSnapshot {
    /// Captures one existing module without enumerating controls for the rest
    /// of the graph. Ports come from the instance captured at build/swap time.
    pub(crate) fn module_snapshot_with_ports(
        &self,
        id: &str,
        module_ports: &IndexMap<String, ModulePorts>,
    ) -> Result<RuntimeModuleSnapshot, crate::RpcError> {
        let info = self
            .state
            .lock()
            .unwrap()
            .modules
            .get(id)
            .cloned()
            .ok_or_else(|| {
                crate::RpcError::new(
                    crate::RpcErrorCode::UnknownModule,
                    format!("unknown module: {id}"),
                )
            })?;
        let ports = module_ports.get(id).ok_or_else(|| {
            crate::RpcError::new(
                crate::RpcErrorCode::Internal,
                format!("missing instance ports for module: {id}"),
            )
        })?;
        let controls = self
            .control_surfaces
            .lock()
            .unwrap()
            .get(id)
            .map(|surface| snapshot_controls(surface.as_ref()))
            .unwrap_or_default();
        Ok(RuntimeModuleSnapshot {
            info,
            ports: RuntimePortInfo {
                inputs: ports.inputs.clone(),
                outputs: ports.outputs.clone(),
            },
            controls,
            timeline: None,
        })
    }

    /// Builds a serializable RPC snapshot of topology, controls, and status.
    pub fn full_snapshot(&self) -> RuntimeFullSnapshot {
        self.full_snapshot_with_ports(&IndexMap::new())
    }

    pub(crate) fn full_snapshot_with_ports(
        &self,
        module_ports: &IndexMap<String, ModulePorts>,
    ) -> RuntimeFullSnapshot {
        let state = self.state.lock().unwrap();
        let status = state.status();
        let mut module_infos: Vec<_> = state.modules.values().cloned().collect();
        // What the piece lists to show, so each listed control reads by its
        // label (see `Invention::label_controls`).
        let shown = (state.document.as_ref())
            .map(|document| document.shown_controls.clone())
            .unwrap_or_default();
        // Names live in the retained document, which a name-only edit changes
        // without touching `modules`, so a read fills them in from there.
        if let Some(document) = &state.document {
            let names: HashMap<&str, &str> = (document.modules.iter())
                .filter_map(|spec| Some((spec.id.as_str(), spec.name.as_deref()?)))
                .collect();
            for info in &mut module_infos {
                info.name = names.get(info.id.as_str()).map(|name| name.to_string());
            }
        }
        let connections = state.connections.clone();
        drop(state);

        let controls = self.control_surfaces.lock().unwrap();
        let modules = module_infos
            .into_iter()
            .map(|info| {
                let mut control_snapshots = controls
                    .get(&info.id)
                    .map(|surface| snapshot_controls(surface.as_ref()))
                    .unwrap_or_default();
                for control in &mut control_snapshots {
                    let meta = std::slice::from_mut(&mut control.meta);
                    super::shown_controls::label(&shown, &info.id, meta);
                }

                RuntimeModuleSnapshot {
                    ports: module_ports
                        .get(&info.id)
                        .map(|ports| RuntimePortInfo {
                            inputs: ports.inputs.clone(),
                            outputs: ports.outputs.clone(),
                        })
                        .unwrap_or_default(),
                    info,
                    controls: control_snapshots,
                    timeline: None,
                }
            })
            .collect();

        RuntimeFullSnapshot {
            status,
            modules,
            connections,
        }
    }
}

fn snapshot_controls(surface: &(dyn ControlSurface + Send + Sync)) -> Vec<RuntimeControlSnapshot> {
    surface
        .controls()
        .into_iter()
        .map(|meta| {
            let value = surface.get_control(&meta.key).ok();
            RuntimeControlSnapshot { meta, value }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{RuntimeModuleSnapshot, RuntimePortInfo};
    use crate::{
        ControlMeta, RenderEngine, RuntimeConnectionInfo, RuntimeModuleInfo, RuntimeStatus,
    };

    fn module(id: &str, module_type: &str, config: serde_json::Value) -> RuntimeModuleSnapshot {
        RuntimeModuleSnapshot {
            info: RuntimeModuleInfo {
                id: id.to_string(),
                module_type: module_type.to_string(),
                config,
                name: None,
            },
            ports: RuntimePortInfo::default(),
            controls: Vec::new(),
            timeline: None,
        }
    }

    fn empty_status() -> RuntimeStatus {
        RuntimeStatus {
            running: false,
            paused: false,
            sample_rate: 48_000,
            module_count: 0,
            connection_count: 0,
            diagnostics: None,
            session: None,
            render: None,
        }
    }

    #[test]
    fn to_invention_maps_modules_and_ports() {
        let snapshot = RuntimeFullSnapshot {
            status: empty_status(),
            modules: vec![
                module(
                    "osc",
                    "oscillator",
                    serde_json::json!({ "frequency": 440.0 }),
                ),
                RuntimeModuleSnapshot {
                    info: RuntimeModuleInfo {
                        name: Some("Output".into()),
                        ..module("dac", "dac", serde_json::Value::Null).info
                    },
                    ..module("dac", "dac", serde_json::Value::Null)
                },
            ],
            connections: vec![
                // Named ports survive.
                RuntimeConnectionInfo {
                    from: "osc".into(),
                    from_port: "audio".into(),
                    to: "dac".into(),
                    to_port: "audio".into(),
                },
                // Empty port strings collapse to None.
                RuntimeConnectionInfo {
                    from: "osc".into(),
                    from_port: String::new(),
                    to: "dac".into(),
                    to_port: String::new(),
                },
            ],
        };

        let invention = snapshot.to_invention();

        assert_eq!(invention.modules.len(), 2);
        assert_eq!(invention.modules[0].id, "osc");
        assert_eq!(invention.modules[0].module_type, "oscillator");
        assert_eq!(invention.modules[0].config["frequency"], 440.0);
        assert_eq!(invention.modules[0].name, None);
        assert_eq!(invention.modules[1].name.as_deref(), Some("Output"));

        assert_eq!(invention.connections.len(), 2);
        assert_eq!(invention.connections[0].from_port.as_deref(), Some("audio"));
        assert_eq!(invention.connections[0].to_port.as_deref(), Some("audio"));
        assert_eq!(invention.connections[1].from_port, None);
        assert_eq!(invention.connections[1].to_port, None);
    }

    #[test]
    fn control_overrides_skips_unknown_values() {
        let mut osc = module("osc", "oscillator", serde_json::Value::Null);
        osc.controls = vec![
            RuntimeControlSnapshot {
                meta: ControlMeta::number("frequency", "oscillator frequency"),
                value: Some(ControlValue::Number(220.0)),
            },
            RuntimeControlSnapshot {
                meta: ControlMeta::number("phase", "oscillator phase"),
                value: None,
            },
        ];

        let snapshot = RuntimeFullSnapshot {
            status: empty_status(),
            modules: vec![osc],
            connections: Vec::new(),
        };

        let overrides = snapshot.control_overrides();
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[0].0, "osc");
        assert_eq!(overrides[0].1, "frequency");
        assert_eq!(overrides[0].2, ControlValue::Number(220.0));
    }

    #[test]
    fn round_trips_a_built_invention_through_render_engine() {
        const INVENTION: &str = r#"{
            "version": "1.0.0",
            "title": "round-trip",
            "modules": [
                { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
                { "id": "vca", "type": "vca", "config": {} },
                { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
            ],
            "connections": [
                { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
                { "from": "vca", "from_port": "audio", "to": "dac", "to_port": "audio" }
            ]
        }"#;

        let mut engine = RenderEngine::new(48_000);
        engine.load_json(INVENTION).unwrap();
        // Diverge a control from its build-time config value.
        engine
            .set_control("vca", "level", ControlValue::Number(0.5))
            .unwrap();

        let snapshot = engine.full_snapshot();
        let invention = snapshot.to_invention();

        // Topology reconstructs: rebuilding the derived invention succeeds and
        // yields the same module/connection counts.
        let mut rebuilt = RenderEngine::new(48_000);
        rebuilt
            .load_json(&invention.to_json().unwrap())
            .expect("snapshot-derived invention rebuilds");
        let rebuilt_snapshot = rebuilt.full_snapshot();
        assert_eq!(rebuilt_snapshot.modules.len(), snapshot.modules.len());
        assert_eq!(
            rebuilt_snapshot.connections.len(),
            snapshot.connections.len()
        );

        // The runtime mutation is captured as an override and re-applies cleanly.
        let overrides = snapshot.control_overrides();
        assert!(overrides.iter().any(|(module, key, value)| module == "vca"
            && key == "level"
            && *value == ControlValue::Number(0.5)));
        for (module, key, value) in overrides {
            rebuilt.set_control(&module, &key, value).unwrap();
        }
        assert_eq!(
            rebuilt.get_control("vca", "level").unwrap(),
            ControlValue::Number(0.5)
        );
    }

    #[test]
    fn set_control_coerces_a_stringified_numeric_write() {
        // Mirrors a failure seen in practice: an MCP client stringifies the value, so
        // a numeric control receives ControlValue::String("0.5"). The runtime
        // must coerce it against the control's declared kind and land a number.
        const INVENTION: &str = r#"{
            "version": "1.0.0",
            "title": "coercion",
            "modules": [
                { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
                { "id": "vca", "type": "vca", "config": {} },
                { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
            ],
            "connections": [
                { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
                { "from": "vca", "from_port": "audio", "to": "dac", "to_port": "audio" }
            ]
        }"#;

        let mut engine = RenderEngine::new(48_000);
        engine.load_json(INVENTION).unwrap();
        engine
            .set_control("vca", "level", ControlValue::String("0.5".to_string()))
            .expect("stringified numeric write coerces and lands");
        assert_eq!(
            engine.get_control("vca", "level").unwrap(),
            ControlValue::Number(0.5)
        );

        // The retained document also records the coerced (typed) value, so a
        // save/reload round-trip stays numeric rather than persisting a string.
        let overrides = engine.full_snapshot().control_overrides();
        assert!(overrides.iter().any(|(module, key, value)| module == "vca"
            && key == "level"
            && *value == ControlValue::Number(0.5)));
    }

    #[test]
    fn set_controls_applies_a_batch_in_one_call() {
        use crate::invention::orchestration::OrchestrationRuntime;
        use crate::ControlWrite;

        const INVENTION: &str = r#"{
            "version": "1.0.0",
            "title": "batch",
            "modules": [
                { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
                { "id": "vca", "type": "vca", "config": {} },
                { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
            ],
            "connections": [
                { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
                { "from": "vca", "from_port": "audio", "to": "dac", "to_port": "audio" }
            ]
        }"#;

        let mut engine = RenderEngine::new(48_000);
        engine.load_json(INVENTION).unwrap();

        // A conducting-style gesture: several controls in one call, with one
        // stringified value to confirm the batch path coerces like the single.
        let writes = vec![
            ControlWrite::new(
                "vca".to_string(),
                "level".to_string(),
                ControlValue::Number(0.8),
            ),
            ControlWrite::new(
                "osc".to_string(),
                "frequency".to_string(),
                ControlValue::String("330".to_string()),
            ),
        ];
        engine.set_controls(&writes).expect("batch applies");

        assert_eq!(
            engine.get_control("vca", "level").unwrap(),
            ControlValue::Number(0.8)
        );
        assert_eq!(
            engine.get_control("osc", "frequency").unwrap(),
            ControlValue::Number(330.0)
        );
    }
}
