//! The switches for resting and retiring (see
//! `crate::invention::development::rest`), for benches and tests: never
//! reachable from a document or a tool.

use super::RenderEngine;
use crate::invention::development::rest::retire::{RetiringScope, DEFAULT_THRESHOLD_DB};
use crate::invention::render_health::{retire_fractions, GraphCounts};

/// Whether instances retire tails, and at how many decibels under a
/// tail's own peak.
#[derive(Clone, Copy, Debug)]
pub(super) struct Retiring {
    on: bool,
    decibels: f32,
    /// `decibels` as a fraction of the peak, and the fraction a render
    /// short of time retires at (see `crate::invention::render_health`).
    fractions: (f32, f32),
}

impl Default for Retiring {
    fn default() -> Self {
        Self {
            on: true,
            decibels: DEFAULT_THRESHOLD_DB,
            fractions: retire_fractions(DEFAULT_THRESHOLD_DB),
        }
    }
}

impl Retiring {
    /// Retires tails as this says, at the tighter threshold when `short`
    /// of time, for the renders on this thread until dropped.
    pub(super) fn enter(&self, short: bool) -> RetiringScope {
        let fraction = match short {
            true => self.fractions.1,
            false => self.fractions.0,
        };
        RetiringScope::enter(self.on.then_some(fraction))
    }
}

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

    /// Sets whether development instances retire a tail nobody can hear
    /// while this engine renders: a module that rings down (a resonator, a
    /// delay with feedback, a reverb), once nothing feeds it and it has
    /// fallen far enough under its own peak, is cleared so its instance can
    /// rest. Acts only while resting
    /// is on. For benches and tests that compare retiring against not; on
    /// by default. Takes effect from the next block rendered.
    pub fn set_retiring(&mut self, on: bool) {
        self.retiring.on = on;
    }

    /// Whether development instances retire inaudible tails while this
    /// engine renders.
    pub fn retiring(&self) -> bool {
        self.retiring.on
    }

    /// Sets how many decibels under its own peak a tail must fall before it
    /// retires; 80 by default, which every render not played to a device
    /// keeps. A paced render short of time retires at 60 dB, or at this
    /// when it is fewer (see [`Self::set_paced`]). A value that is not a
    /// positive number is ignored. For tests and benches. Takes effect from
    /// the next block rendered.
    pub fn set_retire_threshold(&mut self, decibels: f32) {
        if decibels > 0.0 && decibels.is_finite() {
            self.retiring.decibels = decibels;
            self.retiring.fractions = retire_fractions(decibels);
        }
    }

    /// How many decibels under its own peak a tail falls before it retires.
    pub fn retire_threshold(&self) -> f32 {
        self.retiring.decibels
    }

    /// How many times development instances, at any depth (each voice of a
    /// voiced instance counts), retired a tail since the invention loaded,
    /// those an edit or reload since replaced or removed included: the
    /// status's `render.tails_retired`.
    pub fn tails_retired(&self) -> u64 {
        let Some(graph) = &self.graph else {
            return 0;
        };
        GraphCounts::of(&graph.lock().unwrap()).tails_retired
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
