//! Reading, playing and editing an invention by module and control id: the
//! surface a live runtime and an offline render share.

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;

use crate::control_request::RequestId;
use crate::invention::declared::Queued;
use crate::invention::graph::SignalGraph;
use crate::invention::publish::LiveGraph;
use crate::invention::runtime::controls::listed_controls;
use crate::invention::runtime::{ControlSurfaceInstance, GraphCommandError};
use crate::{ControlMeta, ControlValue, ControlWrite, ControlWriteIntent, RpcEventSink};

use super::state::{RuntimeConnectionInfo, RuntimeModuleInfo, RuntimeState, RuntimeStatus};

pub(crate) mod authored;
mod control_writes;
pub(crate) mod controller;

pub use controller::RuntimeController;

/// Read/write orchestration surface shared by live and render runtimes.
pub trait OrchestrationRuntime {
    /// Returns the current runtime status.
    fn status(&self) -> RuntimeStatus;
    /// Returns the current module snapshot.
    fn list_modules(&self) -> Vec<RuntimeModuleInfo>;
    /// Returns the current connection snapshot.
    fn list_connections(&self) -> Vec<RuntimeConnectionInfo>;
    /// Returns control metadata for one module or for all modules with controls.
    fn list_controls(
        &self,
        module_id: Option<&str>,
    ) -> Result<Vec<(String, Vec<ControlMeta>)>, GraphCommandError>;
    /// Reads a control value from a specific module.
    fn get_control(&self, module_id: &str, key: &str) -> Result<ControlValue, GraphCommandError>;
    /// Updates a control value on a specific module.
    fn set_control(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
    ) -> Result<(), GraphCommandError>;

    /// Updates a control value, recording it in the retained document only
    /// when the write is meant as the module's new starting state.
    ///
    /// Defaults to [`Self::set_control`] — authoring — for runtimes with no
    /// concurrent clients to conflict with, notably offline render.
    fn set_control_with_intent(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        intent: ControlWriteIntent,
    ) -> Result<(), GraphCommandError> {
        let _ = intent;
        self.set_control(module_id, key, value)
    }

    /// Applies a batch of control writes in order within one call, so a
    /// multi-control conducting gesture lands together rather than smeared
    /// across separate requests. Each write carries its own intent and goes
    /// through [`Self::set_control_with_intent`] (same coercion, same refusal
    /// of non-finite numbers). Fails on the first bad write;
    /// writes already applied before it stand. A front door's batch is
    /// checked whole first instead (see
    /// [`RunningInvention::write_controls`](crate::RunningInvention::write_controls)).
    fn set_controls(&self, writes: &[ControlWrite]) -> Result<(), GraphCommandError> {
        for write in writes {
            self.set_control_with_intent(
                &write.module_id,
                &write.key,
                write.value.clone(),
                write.intent,
            )?;
        }
        Ok(())
    }
}

/// A late-bindable event sink shared by every clone of a runtime's snapshot.
///
/// Built empty; the daemon installs a sink after `start()` (see
/// [`crate::RunningInvention::set_event_sink`]). Scripts and agents capture a
/// snapshot at build time — before the sink lands — so the slot is shared by
/// `Arc` and read at emit time, letting those already-running writers observe
/// the sink once it is installed. Emission runs on control/script threads, never
/// the audio callback, so the mutex here does not touch the hot path.
pub type EventSinkSlot = Arc<Mutex<Option<Arc<dyn RpcEventSink>>>>;

/// What a front door is told when a control write is taken: the value as
/// coerced, and the request it was submitted as. `request` is `None` when
/// the write applied as it was made (offline, while building, an
/// undeclared control) or travels in `published`, the publication it applies with;
/// `lost` when it lost to a higher-ranked write as it was made and
/// applied nothing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ControlAck {
    pub(crate) value: ControlValue,
    pub(crate) request: Option<RequestId>,
    pub(crate) lost: bool,
    pub(crate) published: Option<u64>,
}

impl ControlAck {
    fn new(value: ControlValue, queued: &Queued) -> Self {
        Self {
            value,
            request: queued.id,
            lost: queued.lost,
            published: queued.published,
        }
    }
}

/// Cloneable read-oriented view over runtime state and control surfaces.
#[derive(Clone)]
pub struct RuntimeSnapshot {
    /// The modules, connections and retained document. Hold its lock only
    /// to read it: most methods here take it.
    pub state: Arc<Mutex<RuntimeState>>,
    /// Each module's controls, by module id. Clone a surface out before
    /// writing it: a write may look its targets up here.
    pub control_surfaces: Arc<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    /// Where recorded control writes announce themselves; empty until a host
    /// installs a sink. Offline render runtimes leave it empty.
    pub(crate) event_sink: EventSinkSlot,
    /// The live graph, whose request log counts the writes that reach a
    /// module without a request. `None` offline.
    pub(crate) live: Option<LiveGraph>,
    /// An offline render's graph, whose timed writes that applied are
    /// recorded before an authored write made now (see
    /// `render::timed_writes`). `None` live.
    pub(crate) offline: Option<std::sync::Weak<Mutex<SignalGraph>>>,
}

#[derive(Clone, Debug)]
pub(crate) struct ModulePorts {
    pub(crate) inputs: Vec<String>,
    pub(crate) outputs: Vec<String>,
}

impl RuntimeSnapshot {
    /// Returns aggregate status for the current invention.
    pub fn status(&self) -> RuntimeStatus {
        self.state.lock().unwrap().status()
    }

    /// Returns a copy of the current module snapshot.
    pub fn list_modules(&self) -> Vec<RuntimeModuleInfo> {
        self.state
            .lock()
            .unwrap()
            .modules
            .values()
            .cloned()
            .collect()
    }

    /// Returns a copy of the current connection snapshot.
    pub fn list_connections(&self) -> Vec<RuntimeConnectionInfo> {
        self.state.lock().unwrap().connections.clone()
    }

    /// Lists controls for a single module or all modules with control
    /// surfaces, each control the piece lists to show by the label it gives.
    /// This takes the state lock, so it is never called while that lock is
    /// held.
    pub fn list_controls(
        &self,
        module_id: Option<&str>,
    ) -> Result<Vec<(String, Vec<ControlMeta>)>, GraphCommandError> {
        listed_controls(&self.control_surfaces, &self.state, module_id)
    }

    /// Reads the current value of a module control.
    pub fn get_control(
        &self,
        module_id: &str,
        key: &str,
    ) -> Result<ControlValue, GraphCommandError> {
        let controls = self.control_surfaces.lock().unwrap();
        let surface = controls
            .get(module_id)
            .ok_or_else(|| GraphCommandError::UnknownModule(module_id.to_string()))?;
        surface
            .get_control(key)
            .map_err(GraphCommandError::ControlError)
    }

    /// Returns the declarative document describing the current graph (see
    /// [`RuntimeState::document`]).
    pub fn document(&self) -> Option<crate::Invention> {
        // A timed edit that has landed is adopted first, as
        // `RunningInvention::document` does, so the document is what plays.
        if let Some(live) = &self.live {
            live.adopt_landed();
        }
        // Offline, the authored timed writes the render applied are
        // recorded first, for the same reason.
        self.settle_offline_authored();
        self.state.lock().unwrap().document()
    }
}
