//! `FugueEngine.reloadInvention`: a new document applied to the loaded
//! graph as the live engine reloads one.

use wasm_bindgen::prelude::*;

use super::WasmFugueEngine;
use crate::rpc::RpcError;
use crate::{Invention, ReloadError, ReloadReport};

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = reloadInvention)]
    /// Reloads `json` (invention JSON) into the loaded graph as the live
    /// engine reloads a document (see [`RenderEngine::reload`]): unchanged
    /// modules keep their state, and nothing changes when it is refused.
    /// Returns the report (`added`, `removed`, `swapped`,
    /// `controls_updated`, `connections_added`, `connections_removed`,
    /// `unchanged`, and `controls_failed` and `warnings` when not empty) as
    /// JSON text. It builds the whole document once to validate it: never
    /// call it on an AudioWorklet's thread. A refusal throws JSON text:
    /// `{"invalid": reason}` for a document that does not validate, or
    /// `{"apply": error}` with the daemon's error (`code`, `message`) for a
    /// difference that cannot be made.
    ///
    /// [`RenderEngine::reload`]: crate::RenderEngine::reload
    pub fn reload_invention(&mut self, json: &str) -> Result<String, JsValue> {
        let invention = parse(json)?;
        report(self.inner.reload(invention))
    }
}

fn parse(json: &str) -> Result<Invention, JsValue> {
    serde_json::from_str(json).map_err(|err| refusal(ReloadError::Invalid(err.to_string())))
}

fn report(reloaded: Result<ReloadReport, ReloadError>) -> Result<String, JsValue> {
    let report = reloaded.map_err(refusal)?;
    let value = serde_json::to_value(&report).map_err(|err| JsValue::from_str(&err.to_string()))?;
    Ok(value.to_string())
}

/// A reload's refusal as the JSON text a binding throws.
fn refusal(error: ReloadError) -> JsValue {
    let body = match error {
        ReloadError::Invalid(reason) => serde_json::json!({ "invalid": reason }),
        ReloadError::Apply(error) => serde_json::json!({ "apply": RpcError::from(error) }),
    };
    JsValue::from_str(&body.to_string())
}
