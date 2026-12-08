//! The switch for resting (see `crate::invention::development::rest`),
//! for benches and tests: never reachable from a document or a tool.

use super::RenderEngine;

impl RenderEngine {
    /// Sets whether development instances may rest while this engine
    /// renders: skipped while nothing they play can be heard, as heard.
    /// For benches and tests that compare resting against not; the default
    /// is the engine's. Takes effect from the next block rendered.
    pub fn set_resting(&mut self, on: bool) {
        self.resting = on;
    }

    /// Whether development instances may rest while this engine renders.
    pub fn resting(&self) -> bool {
        self.resting
    }

    /// How many development instances, at any depth (each voice of a
    /// voiced instance counts), rested through the last block rendered.
    pub fn resting_instances(&self) -> usize {
        let Some(graph) = &self.graph else {
            return 0;
        };
        let graph = graph.lock().unwrap();
        (graph.modules.values())
            .map(|instance| instance.module().resting_instances())
            .sum()
    }
}

#[cfg(test)]
impl RenderEngine {
    /// Loads `invention` with the module types of `registry`, for tests
    /// with test-only types.
    pub(crate) fn load_with(
        &mut self,
        invention: crate::Invention,
        registry: crate::ModuleRegistry,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let builder = crate::InventionBuilder::with_registry(self.sample_rate, registry);
        let (runtime, handles) = builder.build(invention)?;
        *self.handles.lock().unwrap() = handles;
        self.install_runtime(runtime);
        Ok(())
    }
}
