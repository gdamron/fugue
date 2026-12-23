//! The workers that answer `agent` modules' requests: each builds a packet
//! from the running invention, asks a backend, and applies what it answers.

use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::invention::{RuntimeController, RuntimeModuleInfo};
use crate::module_workers::{module_controls, ModuleWorkers, Stopped};
use crate::modules::AgentControls;
use crate::ControlValue;

mod backends;
mod context;
mod controls;
mod response;

use backends::{call_backend, stubbed_backend};
use context::{build_request_packet, history_limits, trim_history};
use controls::{get_bool, get_number, get_string, now_ms, set_string};
use response::{apply_response, parse_json_response, validate_response};

/// Manages one background worker per running `agent` module.
///
/// Workers are started when an invention starts or an `agent` module is added at
/// runtime, and stopped when their module or invention is removed. Keeping
/// this manager outside the audio graph avoids network calls, process
/// spawning, JSON parsing, and history allocation on the audio thread.
#[derive(Default)]
pub struct AgentManager {
    /// Workers take no commands, only their stop.
    hosts: ModuleWorkers<Infallible>,
    /// Whether workers started from now on answer every request from a
    /// stub rather than their backend (see [`Self::set_stubbed`]).
    stubbed: AtomicBool,
}

impl AgentManager {
    /// Stubs every agent backend for workers started from now on: a request
    /// is refused as stubbed, contacting no network service and starting no
    /// local process, and the agent reports that as its `last_error`, so
    /// the invention plays as it does with no backend available. For test
    /// renders; agents call their backends unless this is set.
    pub fn set_stubbed(&self, stubbed: bool) {
        self.stubbed.store(stubbed, Ordering::Relaxed);
    }

    /// Starts workers for every `agent` module in the current runtime.
    pub fn start_all(&self, controller: RuntimeController) {
        for module in controller.snapshot.list_modules() {
            self.start_module(controller.clone(), module);
        }
    }

    /// Starts or restarts the worker for a single `agent` module.
    ///
    /// The module's original config is kept as the static orchestration
    /// spec. Mutable controls such as `prompt`, `backend`, and `enabled`
    /// are read from the runtime control surface each time a request is
    /// serviced.
    pub fn start_module(&self, controller: RuntimeController, module: RuntimeModuleInfo) {
        if module.module_type != "agent" {
            return;
        }

        let RuntimeModuleInfo { id, config, .. } = module;
        let Some(controls) = module_controls(&controller, &id) else {
            return;
        };
        let stubbed = self.stubbed.load(Ordering::Relaxed);
        self.hosts.start(id.clone(), move |commands, stopped| {
            run_host(id, controls, config, controller, commands, stopped, stubbed)
        });
    }

    /// Stops the worker associated with `module_id`, if one is running.
    pub fn stop_module(&self, module_id: &str) {
        self.hosts.stop(module_id);
    }

    /// Stops all running agent workers.
    pub fn stop_all(&self) {
        self.hosts.stop_all();
    }

    /// How many agent workers are running.
    #[cfg(test)]
    pub(crate) fn running(&self) -> usize {
        self.hosts.running()
    }
}

/// Serves one `agent` module's trigger and reset edges until `commands`
/// disconnects.
///
/// It reads and writes the `controls` of the module it was started for, never
/// those now under its id: a module that replaces it has a worker of its own,
/// and a request answered as the two change places is the old module's.
fn run_host(
    module_id: String,
    controls: AgentControls,
    config: Value,
    controller: RuntimeController,
    commands: Receiver<Infallible>,
    stopped: Stopped,
    stubbed: bool,
) {
    let controls = &controls;
    set_string(controls, "status", "idle");
    set_string(controls, "last_error", "");

    let mut last_request_at: Option<Instant> = None;
    let mut history: Vec<Value> = Vec::new();

    loop {
        let waited = commands.recv_timeout(Duration::from_millis(25));
        if waited == Err(RecvTimeoutError::Disconnected) {
            set_string(controls, "status", "stopped");
            return;
        }

        if controls.claim_reset() {
            history.clear();
            set_string(controls, "history", "[]");
            set_string(controls, "last_error", "");
            set_string(controls, "last_apply_error", "");
            set_string(controls, "status", "idle");
        }

        // A trigger that lands while the agent is disabled is left unclaimed,
        // so enabling the agent answers it.
        if !get_bool(controls, "enabled") {
            continue;
        }

        if !controls.claim_trigger() {
            continue;
        }

        let cooldown = get_number(controls, "cooldown").max(0.0);
        let cooldown = Duration::try_from_secs_f32(cooldown).unwrap_or(Duration::MAX);
        if let Some(last) = last_request_at {
            if last.elapsed() < cooldown {
                continue;
            }
        }
        last_request_at = Some(Instant::now());

        let config = with_definition_model(&config, controls);
        if let Err(error) = service_request(
            &module_id,
            controls,
            &config,
            &controller,
            &mut history,
            stubbed,
            &stopped,
        ) {
            if stopped.is_set() {
                continue;
            }
            eprintln!("[agent:{}] error: {}", module_id, error);
            set_string(controls, "status", "error");
            set_string(controls, "last_error", &error);
        }
    }
}

/// The module's config as its backend reads it: with its definition's
/// default model as `model` when the config names none (a `null` names
/// none, as backends read it). A `model` in the config wins; with neither,
/// the backend chooses.
fn with_definition_model<'a>(
    config: &'a Value,
    controls: &AgentControls,
) -> std::borrow::Cow<'a, Value> {
    let model = (controls.definition()).and_then(|definition| definition.model());
    match model {
        Some(model) if config.get("model").and_then(Value::as_str).is_none() => {
            let mut config = config.clone();
            match config.as_object_mut() {
                Some(object) => {
                    object.insert("model".to_string(), Value::from(model));
                }
                None => config = json!({ "model": model }),
            }
            std::borrow::Cow::Owned(config)
        }
        _ => std::borrow::Cow::Borrowed(config),
    }
}

/// Services one queued trigger for an agent module.
///
/// The request lifecycle is: build context, call backend, parse and
/// validate response, apply configured writes, then append bounded history.
/// Any failure is surfaced via the module's status/error controls rather
/// than panicking the runtime.
fn service_request(
    module_id: &str,
    controls: &AgentControls,
    config: &Value,
    controller: &RuntimeController,
    history: &mut Vec<Value>,
    stubbed: bool,
    stopped: &Stopped,
) -> Result<(), String> {
    set_string(controls, "status", "building_context");
    set_string(controls, "last_error", "");
    set_string(controls, "last_apply_error", "");

    let packet = build_request_packet(module_id, controls, config, controller, history)?;

    set_string(controls, "status", "requesting");
    let backend = get_string(controls, "backend");
    eprintln!("[agent:{}] requesting via backend '{}'", module_id, backend);
    let result = match stubbed {
        true => stubbed_backend(&backend)?,
        false => call_backend(&backend, config, &packet, stopped)?,
    };

    set_string(controls, "status", "parsing");
    set_string(controls, "last_response", &result.text);

    let response_config = config.get("response").unwrap_or(&Value::Null);
    let format = response_config
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("text");
    let parsed = if format == "text" {
        None
    } else {
        Some(parse_json_response(&result.text).inspect_err(|_err| {
            let preview: String = result.text.chars().take(200).collect();
            eprintln!("[agent:{}] response preview: {}", module_id, preview);
        })?)
    };

    if let Some(parsed) = &parsed {
        validate_response(response_config, parsed)?;
        let shown = parsed.to_string();
        set_string(controls, "last_parsed_response", &shown);
        apply_response(controls, config, controller, parsed)?;
    } else {
        set_string(controls, "last_parsed_response", "");
    }

    let entry = json!({
        "timestamp_ms": now_ms(),
        "request": packet,
        "response": {
            "text": result.text,
            "json": parsed,
            "backend": result.backend,
            "model": result.model
        }
    });
    history.push(entry);
    trim_history(history, &history_limits(config));
    let shown = Value::Array(history.clone()).to_string();
    set_string(controls, "history", &shown);

    let count = get_number(controls, "request_count") as u64 + 1;
    let _ = controls.set_telemetry("request_count", ControlValue::Number(count as f32));
    eprintln!("[agent:{}] request #{} complete", module_id, count);
    set_string(controls, "status", "idle");
    Ok(())
}

#[cfg(test)]
mod tests;
