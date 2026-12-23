//! `FugueEngine.takeViewsInto`: the views reading for a player's audio
//! thread, written as numbers into a buffer the player owns. Unlike
//! `takeLevels` and `getControl`, which build JSON strings and copy the
//! module id into wasm memory each call, a read allocates nothing: the
//! clock is named once, ahead, with `setViewsClock`.

use js_sys::Float64Array;
use wasm_bindgen::prelude::*;

use super::WasmFugueEngine;
use crate::wasm_values::{view_slots, VIEWS_LEN};

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = setViewsClock)]
    /// Names the clock whose beats `takeViewsInto` reads, or none. It copies
    /// the id, so call it when the clock changes (a load or an edit), never
    /// per read.
    pub fn set_views_clock(&mut self, clock: Option<String>) {
        self.views_clock = clock;
    }

    #[wasm_bindgen(js_name = viewsLength)]
    /// The length of the buffer `takeViewsInto` fills.
    pub fn views_length() -> usize {
        VIEWS_LEN
    }

    #[wasm_bindgen(js_name = takeViewsInto)]
    /// Takes the output's levels since the last read (the same stretch
    /// `takeLevels` measures, which then starts over) and the views clock's
    /// beats, written into `out` (length `viewsLength()`) as `[left_peak,
    /// right_peak, left_rms, right_rms, frames, left_overs, right_overs,
    /// non_finite_samples, beats]`. An absent RMS or beats count is NaN.
    /// Returns false, writing nothing, with no piece loaded. Allocates
    /// nothing on the wasm heap, so a player may call it from its audio
    /// thread; the copy out makes one short-lived typed-array view in JS.
    pub fn take_views_into(&mut self, out: &Float64Array) -> Result<bool, JsValue> {
        if out.length() as usize != VIEWS_LEN {
            return Err(JsValue::from_str(
                "views buffer length must be viewsLength()",
            ));
        }
        let Some(reading) = self.inner.take_view_reading(self.views_clock.as_deref()) else {
            return Ok(false);
        };
        out.copy_from(&view_slots(&reading));
        Ok(true)
    }
}
