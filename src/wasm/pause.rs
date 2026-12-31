//! Telling the engine that its host has stopped rendering, and that it
//! renders again.

use wasm_bindgen::prelude::*;

use super::WasmFugueEngine;

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    /// Pauses the loaded piece: writes and edits still apply, but a note
    /// played by hand with no time of its own is refused, so the notes
    /// played meanwhile do not all sound at once as it plays on. Frames
    /// rendered after this fade to silence over 10 ms and then hold; a host
    /// that fades the piece itself and stops rendering, as an AudioWorklet
    /// does, calls it as it stops. Does nothing with nothing loaded; a new
    /// load plays.
    pub fn pause(&self) {
        self.inner.pause();
    }

    /// Resumes a paused piece. The frames after this fade in over 10 ms if
    /// any were rendered since [`pause`](Self::pause), and otherwise follow
    /// on from the last one rendered before it.
    pub fn resume(&self) {
        self.inner.resume();
    }
}
