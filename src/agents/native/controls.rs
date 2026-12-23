//! Reads and writes of a running invention's controls and configs.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::invention::RuntimeController;
use crate::modules::AgentControls;
use crate::ControlValue;

pub(super) fn get_number(controller: &RuntimeController, module_id: &str, key: &str) -> f32 {
    match controller.snapshot.get_control(module_id, key) {
        Ok(ControlValue::Number(value)) => value,
        _ => 0.0,
    }
}

pub(super) fn get_bool(controller: &RuntimeController, module_id: &str, key: &str) -> bool {
    match controller.snapshot.get_control(module_id, key) {
        Ok(ControlValue::Bool(value)) => value,
        _ => false,
    }
}

pub(super) fn get_string(
    controller: &RuntimeController,
    module_id: &str,
    key: &str,
) -> Option<String> {
    match controller.snapshot.get_control(module_id, key) {
        Ok(ControlValue::String(value)) => Some(value),
        _ => None,
    }
}

/// The running `agent` module's controls, looked up afresh so a rebuilt
/// module's are found.
pub(super) fn agent_controls(
    controller: &RuntimeController,
    module_id: &str,
) -> Option<AgentControls> {
    let surfaces = controller.snapshot.control_surfaces.lock().unwrap();
    surfaces
        .get(module_id)?
        .as_any()?
        .downcast_ref::<AgentControls>()
        .cloned()
}

/// Writes an agent telemetry control (`status`, `last_error`, `history`),
/// which `set_control` refuses: telemetry is read-only to everyone but this
/// worker. Live activity is not authored configuration, so it never lands in
/// the retained document either.
pub(super) fn set_telemetry(
    controller: &RuntimeController,
    module_id: &str,
    key: &str,
    value: ControlValue,
) {
    if let Some(controls) = agent_controls(controller, module_id) {
        let _ = controls.set_telemetry(key, value);
    }
}

pub(super) fn set_string(controller: &RuntimeController, module_id: &str, key: &str, value: &str) {
    set_telemetry(
        controller,
        module_id,
        key,
        ControlValue::String(value.to_string()),
    );
}

pub(super) fn control_value_to_json(value: ControlValue) -> Value {
    match value {
        ControlValue::Number(value) => json!(value),
        ControlValue::Bool(value) => json!(value),
        ControlValue::String(value) => json!(value),
    }
}

pub(super) fn string_config(config: &Value, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// `value` as a whole number, however it is spelled (`2.0` is 2), as a
/// module's config reader reads one.
pub(super) fn whole(value: &Value) -> Option<u64> {
    crate::module_config::whole_number::<u64>(value).ok()
}

/// The value at a dotted `path` within `value`, with or without a leading
/// `$.`.
pub(super) fn get_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for part in path.trim_start_matches("$.").split('.') {
        if part.is_empty() {
            continue;
        }
        current = current.get(part)?;
    }
    Some(current)
}

/// Whether `key` is `pattern`, or starts with it when it ends in `*`.
pub(super) fn key_matches(pattern: &str, key: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        key.starts_with(prefix)
    } else {
        key == pattern
    }
}

pub(super) fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}
