//! `FugueEngine.setPaced` and `setForcedSlow`: whether the page's audio
//! thread waits on this engine, and the test hook that slows it (see
//! `RenderEngine::set_paced` and `RenderEngine::set_forced_slow`).

use wasm_bindgen::prelude::*;

use super::WasmFugueEngine;
use crate::ForcedSlow;

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = setPaced)]
    /// Marks this engine as one the audio device waits on (the player's
    /// worklet), so it measures each render against `Date.now()` and is
    /// short of time when renders take over 70% of their audio's duration.
    /// Off by default.
    pub fn set_paced(&mut self, on: bool) {
        self.inner.set_paced(on);
    }

    #[wasm_bindgen(js_name = paced)]
    /// Whether the audio device waits on this engine.
    pub fn paced(&self) -> bool {
        self.inner.paced()
    }

    #[wasm_bindgen(js_name = setForcedSlow)]
    /// Test hook, from the next render: each render takes `share` of its
    /// audio's duration (0.9 = 90%) when `share` is over 0; otherwise one
    /// render a second takes `stall_ms` more when that is over 0; both 0
    /// turns it off.
    pub fn set_forced_slow(&mut self, share: f32, stall_ms: f32) {
        self.inner.set_forced_slow(forced_slow(share, stall_ms));
    }
}

/// The hook `setForcedSlow(share, stallMs)` asks for.
fn forced_slow(share: f32, stall_ms: f32) -> ForcedSlow {
    if share > 0.0 && share.is_finite() {
        ForcedSlow::Share(share)
    } else if stall_ms > 0.0 && stall_ms.is_finite() {
        ForcedSlow::StallEverySecond { ms: stall_ms }
    } else {
        ForcedSlow::Off
    }
}
