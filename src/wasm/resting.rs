//! `FugueEngine.setResting`: the switch for resting, for benches and tests
//! (see `RenderEngine::set_resting`). No document or tool reaches it.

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
}
