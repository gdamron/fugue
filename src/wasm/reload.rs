//! `FugueEngine.reloadInvention` and `FugueEngine.applyReload`: a new
//! document applied to the loaded graph as the live engine reloads one, and
//! the change it made, made again on another engine holding the same graph;
//! and `planReload` and `applyReloadAt`, a reload planned on one engine and
//! timed on another, as the live engine times one.

use wasm_bindgen::prelude::*;

use super::timed_edits::{parse as parse_when, whole_ms};
use super::WasmFugueEngine;
use crate::rpc::{EditWhen, RpcError};
use crate::{Invention, ReloadChange, ReloadError, ReloadReport};

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = reloadInvention)]
    /// Reloads `json` (invention JSON) into the loaded graph as the live
    /// engine reloads a document (see [`RenderEngine::reload`]): unchanged
    /// modules keep their state, and nothing changes when it is refused.
    /// Returns the report (`added`, `removed`, `swapped`,
    /// `controls_updated`, `connections_added`, `connections_removed`,
    /// `unchanged`, and `controls_failed` and `warnings` when not empty) as
    /// `report`. It builds the whole document once to validate it: never
    /// call it on an AudioWorklet's thread. A refusal throws JSON text:
    /// `{"invalid": reason}` for a document that does not validate, or
    /// `{"apply": error}` with the daemon's error (`code`, `message`) for a
    /// difference that cannot be made.
    ///
    /// The text is `{"report": report, "change": change}`, the change to
    /// pass as text to another engine's `applyReload`.
    ///
    /// [`RenderEngine::reload`]: crate::RenderEngine::reload
    pub fn reload_invention(&mut self, json: &str) -> Result<String, JsValue> {
        let invention = parse(json)?;
        let reloaded = self.inner.reload(invention).map_err(refusal)?;
        let body = serde_json::json!({ "report": reloaded.report, "change": reloaded.change });
        Ok(body.to_string())
    }

    #[wasm_bindgen(js_name = applyReload)]
    /// Makes `change_json`, the change another engine's `reloadInvention`
    /// returned, on this one holding the same graph (see
    /// [`RenderEngine::apply_reload`]): nothing is parsed or diffed but the
    /// change, and nothing built but the modules it adds or rebuilds, so it
    /// may run between two renders on an AudioWorklet's thread, as
    /// `applyEdits` does; a change to the piece's developments also loads
    /// and registers them there. Returns the report alone, in JSON text,
    /// as `reloadInvention` gives it under `report`. Each change is made
    /// once, in the order the other engine made them: one made twice or out
    /// of turn on a graph it leaves as it was is not told apart. Refused
    /// with nothing built or changed when this engine holds another graph
    /// than the change was made against: it throws `{"apply": error}` with
    /// the daemon's code for a change the graph moved under (`internal`)
    /// and the message "the graph changed while this change was prepared;
    /// nothing was applied".
    ///
    /// [`RenderEngine::apply_reload`]: crate::RenderEngine::apply_reload
    pub fn apply_reload(&mut self, change_json: &str) -> Result<String, JsValue> {
        let change: ReloadChange = serde_json::from_str(change_json)
            .map_err(|err| refusal(ReloadError::Invalid(format!("invalid change JSON: {err}"))))?;
        report(self.inner.apply_reload(change))
    }

    #[wasm_bindgen(js_name = planReload)]
    /// Plans a timed reload of `json` (invention JSON) against the loaded
    /// graph, changing nothing (see [`RenderEngine::plan_reload`]), and
    /// returns the change as JSON text, to pass to `applyReloadAt` on this
    /// engine or another holding the same graph. It builds the whole
    /// document once to validate it: never call it on an AudioWorklet's
    /// thread. Throws as `reloadInvention` does, and `{"invalid": reason}`
    /// for a document that changes a development's definition.
    ///
    /// [`RenderEngine::plan_reload`]: crate::RenderEngine::plan_reload
    pub fn plan_reload(&self, json: &str) -> Result<String, JsValue> {
        let change = self.inner.plan_reload(parse(json)?).map_err(refusal)?;
        serde_json::to_string(&change).map_err(|err| JsValue::from_str(&err.to_string()))
    }

    #[wasm_bindgen(js_name = applyReloadAt)]
    /// Queues `change_json`, the change `planReload` returned, to land at
    /// `when_json`, the daemon's `when` as JSON text, unless `ttl_ms`
    /// milliseconds pass first (see [`RenderEngine::apply_reload_at`]).
    /// Nothing is parsed or diffed but the change, and nothing built but
    /// the modules it adds or rebuilds, so it may run between two renders
    /// on an AudioWorklet's thread, as `applyEditsAt` does. Returns the
    /// queued request's status as `applyEditsAt` returns one. Throws as
    /// `applyReload` does when this engine holds another graph, and
    /// `{"apply": error}` with the daemon's error when it refuses timing it
    /// (another timed edit waits, say), and the daemon's `invalid_request`
    /// for a `when` or `ttl_ms` it cannot read, as `applyEditsAt` does.
    /// Nothing is queued then.
    ///
    /// [`RenderEngine::apply_reload_at`]: crate::RenderEngine::apply_reload_at
    pub fn apply_reload_at(
        &self,
        change_json: &str,
        when_json: &str,
        ttl_ms: Option<f64>,
    ) -> Result<String, JsValue> {
        let change: ReloadChange = serde_json::from_str(change_json)
            .map_err(|err| refusal(ReloadError::Invalid(format!("invalid change JSON: {err}"))))?;
        let when: EditWhen = parse_when(when_json, "when")?;
        let ttl_ms = ttl_ms.map(whole_ms).transpose()?;
        let status = self
            .inner
            .apply_reload_at(change, &when, ttl_ms)
            .map_err(refusal)?;
        serde_json::to_string(&status).map_err(|err| JsValue::from_str(&err.to_string()))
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
