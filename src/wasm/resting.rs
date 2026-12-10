//! `FugueEngine.setResting` and `setRetiring`: the switches for resting
//! and retiring, for benches and tests (see `RenderEngine::set_resting`
//! and `RenderEngine::set_retiring`). No document or tool reaches them.

use wasm_bindgen::prelude::*;

use super::WasmFugueEngine;

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = setResting)]
    /// Sets whether development instances may rest while this engine
    /// renders, from the next block. For benches that compare resting
    /// against not.
    pub fn set_resting(&mut self, on: bool) {
        self.inner.set_resting(on);
    }

    #[wasm_bindgen(js_name = resting)]
    /// Whether development instances may rest while this engine renders.
    pub fn resting(&self) -> bool {
        self.inner.resting()
    }

    #[wasm_bindgen(js_name = restingInstances)]
    /// How many development instances, each voice counted, rested through
    /// the last block rendered.
    pub fn resting_instances(&self) -> usize {
        self.inner.resting_instances()
    }

    #[wasm_bindgen(js_name = setRetiring)]
    /// Sets whether development instances retire tails nobody can hear
    /// while this engine renders (only while resting is on), from the next
    /// block. For benches that compare retiring against not.
    pub fn set_retiring(&mut self, on: bool) {
        self.inner.set_retiring(on);
    }

    #[wasm_bindgen(js_name = retiring)]
    /// Whether development instances retire inaudible tails while this
    /// engine renders.
    pub fn retiring(&self) -> bool {
        self.inner.retiring()
    }

    #[wasm_bindgen(js_name = setRetireThreshold)]
    /// Sets how many decibels under its own peak a tail falls before it
    /// retires (80 by default), from the next block. For benches.
    pub fn set_retire_threshold(&mut self, decibels: f32) {
        self.inner.set_retire_threshold(decibels);
    }

    #[wasm_bindgen(js_name = retireThreshold)]
    /// How many decibels under its own peak a tail falls before it retires.
    pub fn retire_threshold(&self) -> f32 {
        self.inner.retire_threshold()
    }

    #[wasm_bindgen(js_name = tailsRetired)]
    /// How many times development instances, each voice counted, retired a
    /// tail since the invention loaded, those an edit or reload since
    /// replaced or removed included: the status's `render.tails_retired`.
    pub fn tails_retired(&self) -> f64 {
        self.inner.tails_retired() as f64
    }
}
