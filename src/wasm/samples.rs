//! `FugueEngine.providedSample` and `readProvidedSample`, which give out a
//! file this WebAssembly instance decoded, and `reserveSamples`,
//! `beginSample`, `fillSample` and `finishSample`, which take one into
//! another instance without decoding it there.
//!
//! `provideSample` decodes on the calling thread, which in an AudioWorklet
//! is the thread that renders. A page that also runs an instance on its
//! main thread decodes there instead and passes each file to the worklet's
//! instance in pieces: every call on the taking side does a small, bounded
//! amount of work, so a file can arrive while a piece plays.

use js_sys::{Float32Array, Int16Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use super::WasmFugueEngine;
use crate::modules::sample_loading::in_pieces::{self, Description, Piece};

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = providedSample)]
    /// Describes a file this instance holds (one `provideSample` decoded
    /// here), named as it was provided, for another instance's
    /// `beginSample`: JSON text with `source` (`id@=version:path`),
    /// `sample_rate` (the file's own), `frames` (in each channel),
    /// `channels` (1 or 2), `format` (`"i16"` or `"f32"`, the type its
    /// frames are held as) and `fingerprint` (text that tells these bytes
    /// from others; only `beginSample` reads it). Throws when the file was
    /// not provided to this instance.
    pub fn provided_sample(
        &self,
        package: &str,
        version: &str,
        path: &str,
    ) -> Result<String, JsValue> {
        let description = in_pieces::describe(package, version, path)?;
        serde_json::to_string(&description).map_err(|err| JsValue::from_str(&err.to_string()))
    }

    #[wasm_bindgen(
        js_name = readProvidedSample,
        unchecked_return_type = "Int16Array | Float32Array"
    )]
    /// A copy of up to `frames` frames of `channel` (0, or 1 of a file
    /// with two) of a file this instance holds, from frame `offset`: an
    /// `Int16Array` or a `Float32Array`, as `providedSample` gives its
    /// `format`, shorter where the file ends first and empty past its end.
    /// Throws when the file was not provided here or has no such channel.
    pub fn read_provided_sample(
        &self,
        package: &str,
        version: &str,
        path: &str,
        channel: u32,
        offset: u32,
        frames: u32,
    ) -> Result<JsValue, JsValue> {
        let span = (offset as usize, frames as usize);
        let copied = |piece: Piece<'_>| match piece {
            Piece::I16(piece) => JsValue::from(Int16Array::from(piece)),
            Piece::F32(piece) => JsValue::from(Float32Array::from(piece)),
        };
        Ok(in_pieces::read(
            (package, version, path),
            channel as usize,
            span,
            copied,
        )?)
    }

    #[wasm_bindgen(js_name = reserveSamples)]
    /// Makes room for about `bytes` of files about to be taken (the sum of
    /// `frames` × `channels` × 2 or 4 bytes over their descriptions), so
    /// this instance's memory grows once, here, instead of in `beginSample`
    /// as each arrives. Only a hint: nothing depends on it, and it changes
    /// nothing a caller can read.
    pub fn reserve_samples(&self, bytes: f64) {
        in_pieces::reserve(bytes as usize);
    }

    #[wasm_bindgen(js_name = beginSample)]
    /// Starts taking the file `description` describes (the text another
    /// instance's `providedSample` gave), one file at a time: a file begun
    /// and not finished is dropped. Returns `false`, with nothing to take,
    /// when this instance already holds that file with the same bytes, and
    /// throws for other bytes of a file it holds, as `provideSample` does.
    /// It allocates the channels and writes nothing to them, so it is safe
    /// to call between renders on an AudioWorklet's thread.
    pub fn begin_sample(&mut self, description: &str) -> Result<bool, JsValue> {
        let description: Description = serde_json::from_str(description)
            .map_err(|err| JsValue::from_str(&format!("invalid sample description: {err}")))?;
        Ok(self.intake.begin(&description)?)
    }

    #[wasm_bindgen(js_name = fillSample)]
    /// Appends `chunk`, the next frames of `channel` as `readProvidedSample`
    /// gave them (an `Int16Array` or a `Float32Array`, matching the
    /// description's `format`), to the file being taken: one copy of the
    /// chunk into its place, so the time it takes on an AudioWorklet's
    /// thread is the chunk's size. Throws, with nothing appended, when no
    /// file is being taken, the type or the channel is not the file's, or
    /// the chunk passes its described length.
    pub fn fill_sample(
        &mut self,
        channel: u32,
        #[wasm_bindgen(unchecked_param_type = "Int16Array | Float32Array")] chunk: &JsValue,
    ) -> Result<(), JsValue> {
        let channel = channel as usize;
        if let Some(chunk) = chunk.dyn_ref::<Int16Array>() {
            let len = chunk.length() as usize;
            Ok((self.intake).fill::<i16>(channel, len, |spare| chunk.copy_to_uninit(spare))?)
        } else if let Some(chunk) = chunk.dyn_ref::<Float32Array>() {
            let len = chunk.length() as usize;
            Ok((self.intake).fill::<f32>(channel, len, |spare| chunk.copy_to_uninit(spare))?)
        } else {
            Err(JsValue::from_str(
                "a sample's chunk is an Int16Array or a Float32Array",
            ))
        }
    }

    #[wasm_bindgen(js_name = finishSample)]
    /// Records the file being taken as provided, once every channel has
    /// all its frames, and returns the source it resolves to
    /// (`id@=version:path`): it then resolves, loads and plays as if
    /// `provideSample` had decoded it here. Nothing is decoded and no frame
    /// is copied. Throws, with nothing recorded and the file still being
    /// taken, while a channel is short.
    pub fn finish_sample(&mut self) -> Result<String, JsValue> {
        Ok(self.intake.finish(self.inner.sample_rate())?)
    }
}
