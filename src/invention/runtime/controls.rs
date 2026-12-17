//! Control reads and writes on a running invention, and the listing of a
//! built one's controls before it starts.

use std::sync::Mutex;

use indexmap::IndexMap;

use super::{ControlSurfaceInstance, GraphCommandError, InventionRuntime, RunningInvention};
use crate::invention::state::RuntimeState;
use crate::{ControlMeta, ControlValue};

/// Every module's controls by its surface in `surfaces`, or `module_id`'s
/// alone, each control the piece (in `state`) lists to show by the label
/// it gives. Takes the state lock with the surfaces' lock released, so it
/// is never called while the state lock is held.
pub(crate) fn listed_controls(
    surfaces: &Mutex<IndexMap<String, ControlSurfaceInstance>>,
    state: &Mutex<RuntimeState>,
    module_id: Option<&str>,
) -> Result<Vec<(String, Vec<ControlMeta>)>, GraphCommandError> {
    let mut listed = {
        let controls = surfaces.lock().unwrap();
        if let Some(module_id) = module_id {
            let surface = controls
                .get(module_id)
                .ok_or_else(|| GraphCommandError::UnknownModule(module_id.to_string()))?;
            vec![(module_id.to_string(), surface.controls())]
        } else {
            (controls.iter())
                .map(|(id, surface)| (id.clone(), surface.controls()))
                .filter(|(_, metadata)| !metadata.is_empty())
                .collect()
        }
    };
    let state = state.lock().unwrap();
    if let Some(document) = state.document.as_ref() {
        for (id, metadata) in &mut listed {
            document.label_controls(id, metadata);
        }
    }
    Ok(listed)
}

impl InventionRuntime {
    /// Lists the controls of every module with any, labeled as
    /// [`RunningInvention::list_all_controls`] labels them, before the
    /// piece starts: what a host reads to decide whether to play it in
    /// place of the piece playing, which it then leaves as it was.
    pub fn list_all_controls(&self) -> Vec<(String, Vec<ControlMeta>)> {
        listed_controls(&self.control_surfaces, &self.state, None).unwrap_or_default()
    }
}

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

    /// Lists controls for all modules in the graph, labeled as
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

    /// What the piece's `"as_needed"` sample instruments hold (see
    /// [`crate::SampleLoading`]); all zeros when none is.
    pub fn sample_loading(&self) -> crate::SampleLoading {
        // Read off the state lock: an instrument loading holds its own
        // lock through a decode.
        let loads = self.state.lock().unwrap().sample_loads.clone();
        loads.report()
    }
}
