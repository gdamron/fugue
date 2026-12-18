//! `FugueEngine.applyEditsPlanned`, `FugueEngine.editDocument` and
//! `FugueEngine.editedUnbuilt`: an edit batch reported and its document
//! edited as the daemon's batch is.

use wasm_bindgen::prelude::*;

use super::{rpc_error_value, WasmFugueEngine};
use crate::rpc::{RpcError, RpcErrorCode, StructuralEdit};
use crate::Invention;

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = applyEditsPlanned)]
    /// [`applyEdits`](WasmFugueEngine::apply_edits), planned as the daemon
    /// plans a batch (see [`RenderEngine::apply_edits_planned`]): the
    /// report as JSON text also says what the batch added, removed and
    /// rebuilt (`added`, `removed`, `rebuilt`), how many connections it
    /// added and removed and how many modules it left untouched, beside
    /// `edit_count`, the control fields, `swapped` and `configs`; and the
    /// engine's document keeps the batch's moves and names. It copies the
    /// document and plans on the calling thread: never call it on an
    /// AudioWorklet's. A refusal throws the daemon's error as JSON text.
    ///
    /// [`RenderEngine::apply_edits_planned`]: crate::RenderEngine::apply_edits_planned
    pub fn apply_edits_planned(&self, edits_json: &str) -> Result<String, JsValue> {
        let edits = parse_edits(edits_json)?;
        let report =
            (self.inner.apply_edits_planned(&edits)).map_err(|err| rpc_error_value(&err))?;
        json(&report)
    }

    #[wasm_bindgen(js_name = editDocument)]
    /// `document_json` (invention JSON) with the edits in `edits_json`
    /// applied in order, as the daemon edits its own document for a batch,
    /// checked against this engine's modules, controls and registry (see
    /// [`RenderEngine::edited_document`]), as JSON text. Changes nothing,
    /// in the engine or elsewhere. A refusal throws the daemon's error as
    /// JSON text: `code`, `message` and, when one edit is to blame, `edit`
    /// with its `index`, `op` and `reason`.
    ///
    /// [`RenderEngine::edited_document`]: crate::RenderEngine::edited_document
    pub fn edit_document(&self, document_json: &str, edits_json: &str) -> Result<String, JsValue> {
        let (document, edits) = (parse_document(document_json)?, parse_edits(edits_json)?);
        let edited =
            (self.inner.edited_document(&document, &edits)).map_err(|err| rpc_error_value(&err))?;
        json(&edited)
    }

    #[wasm_bindgen(js_name = editedUnbuilt)]
    /// [`editDocument`](WasmFugueEngine::edit_document) for a batch whose
    /// new modules may not build yet (see
    /// [`RenderEngine::edited_unbuilt`]): the document the batch would
    /// leave, as JSON text, even while this engine cannot build a module
    /// it adds or swaps in (one that plays a recording it was not
    /// provided, say). For learning what the edited document needs before
    /// making the edit, never in place of `editDocument`. Where every such
    /// module builds, the two answer alike. One that does not build is
    /// taken to have every port its wires name, so this can keep a wire
    /// the real edit drops (one to a port the module lacks), and it takes
    /// a config no build would. Writes to such a module are kept as sent:
    /// not clamped, not respelled as the option they name, not mapped from
    /// a part to the whole it makes. Changes nothing. Throws as
    /// `editDocument` does for anything else.
    ///
    /// [`RenderEngine::edited_unbuilt`]: crate::RenderEngine::edited_unbuilt
    pub fn edited_unbuilt(&self, document_json: &str, edits_json: &str) -> Result<String, JsValue> {
        let (document, edits) = (parse_document(document_json)?, parse_edits(edits_json)?);
        let edited =
            (self.inner.edited_unbuilt(&document, &edits)).map_err(|err| rpc_error_value(&err))?;
        json(&edited)
    }
}

fn parse_document(document_json: &str) -> Result<Invention, JsValue> {
    Invention::from_json(document_json).map_err(|err| {
        invalid(format!(
            "invalid invention JSON: {err}; nothing was applied"
        ))
    })
}

pub(super) fn parse_edits(edits_json: &str) -> Result<Vec<StructuralEdit>, JsValue> {
    serde_json::from_str(edits_json)
        .map_err(|err| invalid(format!("invalid edits JSON: {err}; nothing was applied")))
}

/// As the engine's other answers are made: through a `Value`, so an f32
/// reads back as the f64 it holds, as the daemon gives it.
fn json(value: &impl serde::Serialize) -> Result<String, JsValue> {
    let value = serde_json::to_value(value).map_err(|err| JsValue::from_str(&err.to_string()))?;
    Ok(value.to_string())
}

fn invalid(message: String) -> JsValue {
    rpc_error_value(&RpcError::new(RpcErrorCode::InvalidRequest, message))
}
