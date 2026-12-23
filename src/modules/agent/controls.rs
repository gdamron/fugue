//! The agent's controls: its scalars are declared, and its prompts and
//! telemetry strings stay control-side.
//!
//! `enabled` and `cooldown` are declared parameters, applied by the audio
//! thread like any declared control and read back from their cells by the
//! background worker. Rising edges on the `trigger` and `reset` inputs, and
//! each write to the `trigger` and `reset` event controls, are counted on
//! [`EventCounter`]s the audio module records and the worker reads.
//! `request_count` is declared telemetry, written only by the worker.
//!
//! The strings (`prompt`, `system_prompt`, `backend`, and the telemetry
//! `status`, `last_*` and `history`) sit behind a lock only control threads
//! take: the audio module holds the cells and the edge counters, never the
//! lock, so no audio-thread path reaches it. The module's `definition` and,
//! with one, what it `resolved_definition` to are fixed as the module builds
//! and read only.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use crate::audio_thread::ControlLock;

use super::definition::{AgentDefinition, DEFINITION, RESOLVED};

use crate::control_request::{
    Automation, ControlCells, ControlDecl, ControlIndex, ControlTable, DeclKind, EventCounter,
    RtValue,
};
use crate::invention::declared::{Declaration, DeclaredSurface, Queued, Route, WriteOptions};
use crate::traits::{check_listed_control, read_only, ControlSurfaceMap};
use crate::{ControlMeta, ControlSurface, ControlValue, Module};

pub(super) const ENABLED: ControlIndex = ControlIndex(0);
pub(super) const COOLDOWN: ControlIndex = ControlIndex(1);
pub(super) const REQUEST_COUNT: ControlIndex = ControlIndex(2);
pub(super) const TRIGGER: ControlIndex = ControlIndex(3);
pub(super) const RESET: ControlIndex = ControlIndex(4);

const DECLS: &[ControlDecl] = &[
    ControlDecl::new(
        "enabled",
        DeclKind::Bool,
        RtValue::Bool(true),
        "Enable or disable agent requests",
    ),
    ControlDecl::new(
        "cooldown",
        DeclKind::Number {
            min: 0.0,
            max: f32::MAX,
        },
        RtValue::F32(0.0),
        "Minimum time between requests in seconds",
    )
    .unit("s")
    .clamped(0.0, f32::MAX),
    // Written by the agent's worker alone (see `ControlCells`).
    ControlDecl::new(
        "request_count",
        DeclKind::Number {
            min: 0.0,
            max: f32::MAX,
        },
        RtValue::F32(0.0),
        "Completed request count (read-only)",
    )
    .telemetry(),
    // Events: each true write is one edge, as a rising input is. They hold no
    // state, so the document never authors one and a reload never fires
    // one.
    ControlDecl::new(
        "trigger",
        DeclKind::Bool,
        RtValue::Bool(false),
        "Trigger: a true write asks for a request (edges the worker sees together, or within cooldown, make one)",
    )
    .event(),
    ControlDecl::new(
        "reset",
        DeclKind::Bool,
        RtValue::Bool(false),
        "Trigger: a true write clears the agent's history and errors",
    )
    .event(),
];

pub(super) static TABLE: ControlTable = ControlTable::of(DECLS);

/// A text control kept behind the strings' lock.
struct TextDecl {
    key: &'static str,
    description: &'static str,
    /// Whether only the agent's worker writes it.
    telemetry: bool,
}

const fn text(key: &'static str, description: &'static str) -> TextDecl {
    TextDecl {
        key,
        description,
        telemetry: false,
    }
}

const fn telemetry(key: &'static str, description: &'static str) -> TextDecl {
    TextDecl {
        key,
        description,
        telemetry: true,
    }
}

/// The text controls, in the order they are listed.
static TEXTS: [TextDecl; 9] = [
    telemetry("status", "Current agent runtime status (read-only)"),
    telemetry("last_error", "Last agent runtime error (read-only)"),
    text("prompt", "User prompt template"),
    text("system_prompt", "System prompt"),
    text("backend", "Agent backend"),
    telemetry("last_response", "Last raw agent response (read-only)"),
    telemetry(
        "last_parsed_response",
        "Last parsed JSON response (read-only)",
    ),
    telemetry("history", "Bounded request/response history (read-only)"),
    telemetry("last_apply_error", "Last graph apply error (read-only)"),
];

/// Where `key` is in [`TEXTS`].
fn text_index(key: &str) -> Result<usize, String> {
    (TEXTS.iter().position(|decl| decl.key == key)).ok_or_else(|| format!("Unknown control: {key}"))
}

/// Whether only the agent's worker writes `key`.
pub(super) fn is_telemetry(key: &str) -> bool {
    key == "request_count" || TEXTS.iter().any(|decl| decl.telemetry && decl.key == key)
}

/// Rising edges on the `trigger` and `reset` inputs, and writes to the
/// controls of those names. The audio thread records them; the worker
/// claims them.
#[derive(Default)]
pub(super) struct Edges {
    pub(super) trigger: EventCounter,
    pub(super) reset: EventCounter,
    /// The counts workers have claimed up to. Control threads only: kept
    /// with the module, so the worker it starts for and one still serving
    /// the module it replaced never claim the same edge.
    claimed_trigger: AtomicU32,
    claimed_reset: AtomicU32,
}

impl Edges {
    /// Claims the edges `counter` recorded since the last claim: whether
    /// there were any. Only one claimer wins each edge.
    ///
    /// The claim is read before the count, so a claimer that read a count
    /// before another claimed past it fails rather than moving the claim
    /// back.
    fn claim(counter: &EventCounter, claimed: &AtomicU32) -> bool {
        let seen = claimed.load(Ordering::Acquire);
        let count = counter.count();
        seen != count
            && (claimed.compare_exchange(seen, count, Ordering::AcqRel, Ordering::Acquire)).is_ok()
    }
}

/// Shared runtime state for an `agent` module.
///
/// The type is cloneable so the audio graph, runtime APIs, and background
/// worker can all hold handles to the same state. It is the agent's control
/// surface: declared controls go through `DeclaredSurface`, the strings
/// through a lock only control threads take.
#[derive(Clone)]
pub struct AgentControls {
    declared: Arc<DeclaredSurface>,
    cells: Arc<ControlCells>,
    /// The values of [`TEXTS`].
    texts: Arc<ControlLock<[String; TEXTS.len()]>>,
    edges: Arc<Edges>,
    /// The agent package the module runs as, resolved as it built.
    definition: Option<Arc<AgentDefinition>>,
}

impl AgentControls {
    /// Controls holding these starting values, with nothing requested yet. A
    /// negative `cooldown` (in seconds) is held as 0.
    pub fn new(
        enabled: bool,
        prompt: String,
        system_prompt: String,
        backend: String,
        cooldown: f32,
    ) -> Self {
        let cells = Arc::new(ControlCells::new(DECLS.iter().map(|decl| decl.default)));
        cells.publish(ENABLED, RtValue::Bool(enabled));
        cells.publish(COOLDOWN, RtValue::F32(cooldown.max(0.0)));
        Self {
            declared: Arc::new(DeclaredSurface::new(TABLE.clone(), cells.clone())),
            cells,
            texts: Arc::new(ControlLock::new(TEXTS.each_ref().map(
                |decl| match decl.key {
                    "status" => "idle".to_string(),
                    "history" => "[]".to_string(),
                    "prompt" => prompt.clone(),
                    "system_prompt" => system_prompt.clone(),
                    "backend" => backend.clone(),
                    _ => String::new(),
                },
            ))),
            edges: Arc::default(),
            definition: None,
        }
    }

    /// These controls, running as the resolved `definition`: its prompt is
    /// the `system_prompt`, and it reads as `definition` and
    /// `resolved_definition`.
    pub(super) fn with_definition(mut self, definition: AgentDefinition) -> Self {
        self.set_text("system_prompt", definition.system_prompt.clone().into())
            .expect("the agent has a system prompt");
        self.definition = Some(Arc::new(definition));
        self
    }

    /// The resolved definition the module runs as, if it names one.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn definition(&self) -> Option<&AgentDefinition> {
        self.definition.as_deref()
    }

    /// The `definition` control's value: empty without a definition.
    fn definition_reference(&self) -> String {
        (self.definition.as_ref()).map_or_else(String::new, |d| d.reference.clone())
    }

    /// What the audio module holds: the cells and the edge counters, never
    /// the strings' lock.
    pub(super) fn audio_parts(&self) -> (Arc<ControlCells>, Arc<Edges>) {
        (self.cells.clone(), self.edges.clone())
    }

    /// Records a rising edge on the `trigger` input, as the audio module
    /// does. Lock-free.
    ///
    /// The background worker observes this monotonically increasing counter and
    /// services each new value outside the audio thread.
    pub fn increment_trigger(&self) {
        self.edges.trigger.record();
    }

    /// Records a rising edge on the `reset` input, as the audio module does.
    /// Lock-free.
    ///
    /// The worker uses this counter to clear history and errors without doing
    /// that allocation-heavy work in [`crate::Module::process`].
    pub fn increment_reset(&self) {
        self.edges.reset.record();
    }

    /// Edges seen on `trigger` so far, modulo 2^32.
    #[cfg(test)]
    pub(crate) fn trigger_count(&self) -> u32 {
        self.edges.trigger.count()
    }

    /// Edges seen on `reset` so far, modulo 2^32.
    #[cfg(test)]
    pub(crate) fn reset_count(&self) -> u32 {
        self.edges.reset.count()
    }

    /// Whether `other` is a handle on these same controls rather than on a
    /// replacement module's.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn same_instance(&self, other: &AgentControls) -> bool {
        Arc::ptr_eq(&self.edges, &other.edges)
    }

    /// Claims the `trigger` edges no worker has claimed yet: whether there
    /// were any. A claimed edge also shows every control the audio thread
    /// applied before it.
    // The native agent worker claims them; wasm hosts have none yet.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn claim_trigger(&self) -> bool {
        Edges::claim(&self.edges.trigger, &self.edges.claimed_trigger)
    }

    /// Claims the `reset` edges no worker has claimed yet, as
    /// [`Self::claim_trigger`] does.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn claim_reset(&self) -> bool {
        Edges::claim(&self.edges.reset, &self.edges.claimed_reset)
    }

    /// Writes a telemetry control: the agent worker's writer, since
    /// [`ControlSurface::set_control`] refuses them. Refuses any other key.
    // The native agent worker reads it; wasm hosts have none yet.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn set_telemetry(&self, key: &str, value: ControlValue) -> Result<(), String> {
        if key == "request_count" {
            // The worker is this cell's one writer; the module never writes it.
            let count = value.as_number()?.max(0.0);
            self.cells.publish(REQUEST_COUNT, RtValue::F32(count));
            return Ok(());
        }
        if !is_telemetry(key) {
            return Err(format!("Not agent telemetry: {key}"));
        }
        self.set_text(key, value)
    }

    fn set_text(&self, key: &str, value: ControlValue) -> Result<(), String> {
        let index = text_index(key)?;
        let value = value.as_string()?.to_string();
        self.texts.lock().unwrap()[index] = value;
        Ok(())
    }

    /// Holds the strings' lock, for a test proving the audio path never
    /// takes it.
    #[cfg(test)]
    pub(crate) fn hold_state_lock(&self) -> std::sync::MutexGuard<'_, impl Sized> {
        self.texts.lock().unwrap()
    }
}

impl ControlSurface for AgentControls {
    fn controls(&self) -> Vec<ControlMeta> {
        let [enabled, cooldown, request_count, trigger, reset]: [ControlMeta; 5] = self
            .declared
            .controls()
            .try_into()
            .expect("the agent declares five controls");
        let values = self.texts.lock().unwrap().clone();
        let mut controls = vec![enabled];
        controls.extend((TEXTS.iter().zip(values)).map(|(decl, value)| {
            let meta = ControlMeta::string(decl.key, decl.description).with_default(value);
            match decl.telemetry {
                true => meta.read_only(),
                false => meta,
            }
        }));
        controls.extend([
            request_count,
            cooldown,
            trigger,
            reset,
            ControlMeta::string(
                DEFINITION,
                "The installed agent package (id@requirement) the module runs as, set in its config (read-only)",
            )
            .with_default(self.definition_reference())
            .read_only(),
        ]);
        // Only a module running a definition has a resolution to show.
        if let Some(definition) = &self.definition {
            controls.push(
                ControlMeta::string(
                    RESOLVED,
                    "What the definition resolved to: package, version, default model and tools, and the prompt's size and parts (read-only)",
                )
                .with_default(definition.summary.clone())
                .read_only(),
            );
        }
        controls
    }

    fn get_control(&self, key: &str) -> Result<ControlValue, String> {
        if self.declared.declares(key) {
            return self.declared.get_control(key);
        }
        match (key, &self.definition) {
            (DEFINITION, _) => return Ok(self.definition_reference().into()),
            (RESOLVED, Some(definition)) => return Ok(definition.summary.clone().into()),
            _ => {}
        }
        let index = text_index(key)?;
        Ok(self.texts.lock().unwrap()[index].clone().into())
    }

    fn set_control(&self, key: &str, value: ControlValue) -> Result<(), String> {
        if self.declared.declares(key) {
            return self.declared.set_control(key, value);
        }
        if self.refuses_writes(key) {
            return read_only(key);
        }
        self.set_text(key, value)
    }

    fn validate_control(
        &self,
        key: &str,
        value: &ControlValue,
        surfaces: &ControlSurfaceMap,
    ) -> Result<(), String> {
        if self.declared.declares(key) {
            return self.declared.validate_control(key, value, surfaces);
        }
        if self.refuses_writes(key) {
            return read_only(key);
        }
        check_listed_control(&self.controls(), key, value)
    }

    #[allow(private_interfaces)]
    fn bind(&self, route: Route, module: &mut dyn Module) {
        self.declared.bind(route, module);
    }

    fn set_undeclared(&self, key: &str, value: ControlValue) -> Result<(), String> {
        match self.declared.declares(key) {
            true => self.declared.set_undeclared(key, value),
            false => self.set_control(key, value),
        }
    }

    #[allow(private_interfaces)]
    fn activate(&self, route: Route) {
        self.declared.activate(route);
    }

    fn retire(&self) {
        self.declared.retire();
    }

    fn declares(&self, key: &str) -> bool {
        self.declared.declares(key)
    }

    fn refuses_writes(&self, key: &str) -> bool {
        is_telemetry(key) || [DEFINITION, RESOLVED].contains(&key)
    }

    #[allow(private_interfaces)]
    fn submit(
        &self,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
    ) -> Result<Queued, String> {
        match self.declared.declares(key) {
            true => self.declared.submit(key, value, options),
            false => self.set_control(key, value).map(|()| Queued::default()),
        }
    }

    #[allow(private_interfaces)]
    fn declaration(&self, key: &str) -> Option<Declaration> {
        self.declared.declaration(key)
    }

    #[allow(private_interfaces)]
    fn automation(&self, key: &str) -> Option<Automation> {
        self.declared.automation(key)
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

#[cfg(test)]
#[path = "controls_tests.rs"]
mod tests;
