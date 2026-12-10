//! `FugueEngine.setPaced`, `setForcedSlow` and `recordLateRender`: whether
//! the page's audio thread waits on this engine, the test hook that slows
//! it, and the renders the page saw run late (see `RenderEngine::set_paced`,
//! `RenderEngine::set_forced_slow` and `RenderEngine::record_late_render`).
//! What they come to is in `status()`'s `render`.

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

    #[wasm_bindgen(js_name = recordLateRender)]
    /// Notes one render that ran late (the audio fell behind the wall
    /// clock), counted in `status()`'s `render.late_renders` until the next
    /// load.
    pub fn record_late_render(&mut self) {
        self.inner.record_late_render();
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
