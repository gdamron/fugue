//! Inspection and status reporting for `code` modules in an offline render.

use super::RenderEngine;
use crate::invention::runtime::GraphCommandError;
use crate::{ControlValue, RuntimeModuleInfo};

/// Serializable config/state view for a `code` module.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CodeModuleRuntimeInfo {
    /// The module's id.
    pub id: String,
    /// Its script's source.
    pub script: String,
    /// The function called as the script starts: `init` unless configured.
    pub entrypoint: String,
    /// Whether the script runs.
    pub enabled: bool,
    /// How often its tick hook is called, in Hz.
    pub tick_rate: f32,
}

impl RenderEngine {
    /// Returns the current config/state for all `code` modules in the graph.
    pub fn list_code_modules(&self) -> Result<Vec<CodeModuleRuntimeInfo>, GraphCommandError> {
        let modules = self.list_modules().into_iter();
        let code_modules = modules.filter(|module| module.module_type == "code");
        code_modules
            .map(|module| self.code_module(module))
            .collect()
    }

    /// Returns the current config/state for a single `code` module.
    pub fn get_code_module(
        &self,
        module_id: &str,
    ) -> Result<CodeModuleRuntimeInfo, GraphCommandError> {
        let module = (self.list_modules().into_iter())
            .find(|module| module.id == module_id && module.module_type == "code")
            .ok_or_else(|| GraphCommandError::UnknownModule(module_id.to_string()))?;
        self.code_module(module)
    }

    /// The config/state of `module`, a `code` module.
    fn code_module(
        &self,
        module: RuntimeModuleInfo,
    ) -> Result<CodeModuleRuntimeInfo, GraphCommandError> {
        let text = |key| module.config.get(key).and_then(|value| value.as_str());
        let snapshot = self.snapshot();
        Ok(CodeModuleRuntimeInfo {
            script: text("script").unwrap_or_default().to_string(),
            entrypoint: text("entrypoint").unwrap_or("init").to_string(),
            enabled: match snapshot.get_control(&module.id, "enabled")? {
                ControlValue::Bool(value) => value,
                _ => true,
            },
            tick_rate: match snapshot.get_control(&module.id, "tick_rate")? {
                ControlValue::Number(value) => value,
                _ => 0.0,
            },
            id: module.id,
        })
    }

    /// Updates the runtime status string for a `code` module.
    pub fn set_code_module_status(
        &self,
        module_id: &str,
        status: impl Into<String>,
    ) -> Result<(), GraphCommandError> {
        self.snapshot().set_control_transient(
            module_id,
            "status",
            ControlValue::String(status.into()),
        )
    }

    /// Updates the last-error string for a `code` module.
    pub fn set_code_module_error(
        &self,
        module_id: &str,
        error: impl Into<String>,
    ) -> Result<(), GraphCommandError> {
        self.snapshot().set_control_transient(
            module_id,
            "last_error",
            ControlValue::String(error.into()),
        )
    }
}
