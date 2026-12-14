//! Control reads and writes on a running invention.

use super::{GraphCommandError, RunningInvention};
use crate::{ControlMeta, ControlValue};

impl RunningInvention {
    /// Lists the controls available on a specific module, each control
    /// the piece lists to show by the label it gives (see
    /// [`RuntimeSnapshot::list_controls`](crate::RuntimeSnapshot::list_controls)).
    pub fn list_controls(&self, module_id: &str) -> Result<Vec<ControlMeta>, GraphCommandError> {
        let mut listed = self.snapshot().list_controls(Some(module_id))?;
        Ok(listed
            .pop()
            .map(|(_, controls)| controls)
            .unwrap_or_default())
    }

    /// Lists controls for all modules in the graph, labelled as
    /// [`Self::list_controls`] labels them.
    ///
    /// Returns a vec of `(module_id, controls)` pairs, skipping modules with no controls.
    pub fn list_all_controls(&self) -> Vec<(String, Vec<ControlMeta>)> {
        self.snapshot().list_controls(None).unwrap_or_default()
    }

    /// Gets the current value of a module control.
    pub fn get_control(
        &self,
        module_id: &str,
        key: &str,
    ) -> Result<ControlValue, GraphCommandError> {
        let controls = self.control_surfaces.lock().unwrap();
        let control_surface = controls
            .get(module_id)
            .ok_or_else(|| GraphCommandError::UnknownModule(module_id.to_string()))?;
        control_surface
            .get_control(key)
            .map_err(GraphCommandError::ControlError)
    }

    /// Sets the value of a module control, recording it and announcing it as a
    /// `ControlChanged` event.
    ///
    /// Delegates to [`RuntimeSnapshot::set_control`] so the daemon's single-write
    /// RPC path shares the one choke point (coercion, document recording, and
    /// event emission) with batch writes, scripts, and agents.
    ///
    /// [`RuntimeSnapshot::set_control`]: crate::invention::orchestration::RuntimeSnapshot::set_control
    pub fn set_control(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
    ) -> Result<(), GraphCommandError> {
        self.snapshot().set_control(module_id, key, value)
    }
}
