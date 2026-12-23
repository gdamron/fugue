//! `FugueEngine.inspectInvention` and `FugueEngine.diffInventions`: the
//! daemon's bounded reads of documents the page holds
//! (`docs/authored-inspection.md`).

use wasm_bindgen::prelude::*;

use super::{rpc_error_value, WasmFugueEngine};

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = inspectInvention)]
    /// Reads one page of `document` (invention JSON) as `query` (JSON: the
    /// daemon's `selection`, `limit` and `cursor`) asks, stamped with
    /// `revision` (JSON `{session_id, revision}`, the host's own count).
    /// Returns the page as compact JSON text, the daemon's page with a null
    /// `source_path`. `expected_revision` (JSON), when given and not
    /// `revision`, is refused before anything is read. A refusal throws the
    /// daemon's error as JSON text: `code`, `message` and, for a revision
    /// conflict, `conflict`. Reads no engine: the document is the caller's.
    pub fn inspect_invention(
        document: &str,
        revision: &str,
        query: &str,
        expected_revision: Option<String>,
    ) -> Result<String, JsValue> {
        crate::rpc::inspect_document(document, revision, query, expected_revision.as_deref())
            .map_err(|error| rpc_error_value(&error))
    }

    #[wasm_bindgen(js_name = diffInventions)]
    /// One page of what differs between `baseline` (invention JSON, the
    /// piece as last loaded or saved; `kind` is `"loaded"` or `"saved"`)
    /// and `current` (invention JSON), then the values in `sounding` (JSON
    /// `[{module_id, key, value}]`, the controls written as performances,
    /// as they sound) that `current` does not hold. Stamped with `revision`
    /// (JSON `{session_id, revision}`); `query` is JSON `{limit, cursor}`,
    /// or `null` for the first page. Returns the daemon's `Diff` page as
    /// compact JSON text. A refusal throws the daemon's error as JSON text:
    /// `code`, `message` and, for a stale cursor, `conflict`. Reads no
    /// engine: the documents are the caller's.
    pub fn diff_inventions(
        baseline: &str,
        kind: &str,
        current: &str,
        sounding: &str,
        revision: &str,
        query: &str,
    ) -> Result<String, JsValue> {
        let texts = crate::rpc::DiffTexts {
            baseline,
            kind,
            current,
            sounding,
            revision,
            query,
        };
        crate::rpc::diff_documents(&texts).map_err(|error| rpc_error_value(&error))
    }
}
