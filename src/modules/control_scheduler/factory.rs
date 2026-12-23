//! Building control schedulers and attaching them to a runtime's
//! control-surface directory.

use std::sync::Arc;

use super::CONTROL_SCHEDULER_TYPE_ID;
use super::{schedule, ControlScheduler, ControlSchedulerControls, SurfaceDirectory};
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::module_config::{ConfigKey, ConfigReader};

/// Factory for constructing ControlScheduler modules from configuration.
pub struct ControlSchedulerFactory;

const TEMPO_SCALE: ConfigKey = ConfigKey::float("tempo_scale");

impl ModuleFactory for ControlSchedulerFactory {
    fn type_id(&self) -> &'static str {
        CONTROL_SCHEDULER_TYPE_ID
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[
                ("clock", "Gate: each rising edge is a step, the first being step 0 (from the clock output that drives the sequencers, say)"),
                ("reset", "Gate: a rising edge starts the schedule again from step 0; on a clock's own gate at the top level, the clock's reset does instead"),
            ],
            outputs: &[("step", "The current step's number, from 0; -1 before the first clock edge")],
        }
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const {
            &[
                TEMPO_SCALE,
                ConfigKey::json("schedule"),
                ConfigKey::json("tempo_map"),
                ConfigKey::text("tempo_module"),
                ConfigKey::text("tempo_control"),
            ]
        }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        // Read even without a tempo map, so a bad value is refused as written.
        let tempo_scale = ConfigReader::new(CONTROL_SCHEDULER_TYPE_ID, config)
            .float(&TEMPO_SCALE)?
            .unwrap_or(1.0);
        let mut spec =
            schedule::parse_schedule(config.get("schedule").unwrap_or(&serde_json::Value::Null))?;
        // A score tempo map (spliced in via `$asset`) compiles into schedule
        // entries that write a clock's tempo at each change's step boundary.
        if let Some(tempo_map) = config.get("tempo_map").filter(|value| !value.is_null()) {
            let module = config
                .get("tempo_module")
                .and_then(|value| value.as_str())
                .unwrap_or("clock");
            let control = config
                .get("tempo_control")
                .and_then(|value| value.as_str())
                .unwrap_or("bpm");
            spec.extend(schedule::compile_tempo_map(
                tempo_map,
                module,
                control,
                tempo_scale,
            )?);
        }
        let controls = ControlSchedulerControls::new(spec);
        let module = ControlScheduler::new(sample_rate, controls.clone());

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(module)),
            handles: vec![(
                "controls".to_string(),
                Arc::new(controls.clone()) as Arc<dyn std::any::Any + Send + Sync>,
            )],
            control_surface: Some(Arc::new(controls)),
            sink: None,
        })
    }
}

/// The controls in a scheduler's type-erased `controls` handle.
fn controls_in<'a>(
    module_id: &str,
    handle: Option<&'a Arc<dyn std::any::Any + Send + Sync>>,
) -> Result<&'a ControlSchedulerControls, String> {
    handle
        .and_then(|handle| handle.downcast_ref())
        .ok_or_else(|| format!("control_scheduler '{module_id}' is missing its controls handle"))
}

/// Attaches a just-built scheduler, by its `controls` handle, to the
/// directory it resolves its schedule in.
#[cfg(test)]
pub(crate) fn attach_from_handle(
    module_id: &str,
    handle: Option<&Arc<dyn std::any::Any + Send + Sync>>,
    directory: &SurfaceDirectory,
) -> Result<(), String> {
    controls_in(module_id, handle)?.attach(module_id, directory)
}

/// Names a throwaway scheduler copy that is never attached, via its
/// type-erased `controls` handle (see
/// [`ControlSchedulerControls::name_unattached`]). Does nothing for a module
/// that is not a scheduler.
pub(crate) fn name_unattached_from_handles(
    module_id: &str,
    handles: &[(String, Arc<dyn std::any::Any + Send + Sync>)],
) {
    for (_, handle) in handles {
        if let Some(controls) = handle.downcast_ref::<ControlSchedulerControls>() {
            controls.name_unattached(module_id);
        }
    }
}

/// Attaches a just-built scheduler to `directory`, by its `controls` handle,
/// resolving its schedule against `surfaces`: the directory as a pending
/// graph change will leave it, so it may target a module added in the same
/// change. Nothing outside the scheduler changes until the change commits.
pub(crate) fn attach_from_handle_resolving(
    module_id: &str,
    handle: Option<&Arc<dyn std::any::Any + Send + Sync>>,
    directory: &SurfaceDirectory,
    surfaces: &schedule::SurfaceMap,
) -> Result<(), String> {
    controls_in(module_id, handle)?.attach_resolving(module_id, directory, surfaces)
}
