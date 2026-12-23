//! The agent manager where agents cannot run.

use crate::invention::{RuntimeController, RuntimeModuleInfo};

/// The native manager's counterpart where agents cannot run: every method
/// does nothing.
// Braces, not a unit struct, so `AgentManager::default()` reads the same as
// the native manager's constructor at its call sites.
#[derive(Default)]
pub struct AgentManager {}

impl AgentManager {
    /// Does nothing: no agent runs here.
    pub fn set_stubbed(&self, _stubbed: bool) {}
    /// Does nothing: no agent runs here.
    pub fn start_all(&self, _controller: RuntimeController) {}
    /// Does nothing: no agent runs here.
    pub fn start_module(&self, _controller: RuntimeController, _module: RuntimeModuleInfo) {}
    /// Does nothing: no agent runs here.
    pub fn stop_module(&self, _module_id: &str) {}
    /// Does nothing: no agent runs here.
    pub fn stop_all(&self) {}
}
