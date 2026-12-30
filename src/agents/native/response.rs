//! What an agent does with its backend's answer.

use serde_json::Value;

use super::controls::{get_path, set_string};
use crate::control_request::Source;
use crate::invention::declared::WriteOptions;
use crate::invention::write_rule::check_write;
use crate::invention::RuntimeController;
use crate::module_config::whole_number;
use crate::modules::AgentControls;
use crate::{ControlValue, ControlWriteIntent, GraphCommandError};

/// The JSON in `text`: all of it, or its outermost braces when a model wraps
/// its answer in prose.
pub(super) fn parse_json_response(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).or_else(|_| {
        let braced = text.find('{').zip(text.rfind('}'));
        let object = braced.and_then(|(start, end)| text.get(start..=end));
        let object = object.ok_or("response is not JSON")?;
        serde_json::from_str(object).map_err(|err| err.to_string())
    })
}

/// Validates the parsed response before any graph writes occur.
///
/// For `json` responses, Fugue expects the standard envelope
/// `{ kind, summary, payload, confidence, warnings }`. Of the schemas a
/// config can name, only the built-in `fugue.step_pattern.v1` is checked
/// here; any other reaches the backend in the request packet.
pub(super) fn validate_response(response_config: &Value, response: &Value) -> Result<(), String> {
    let format = response_config
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("text");
    if format == "raw_json" {
        return Ok(());
    }

    for key in ["kind", "summary", "payload", "confidence", "warnings"] {
        if response.get(key).is_none() {
            return Err(format!(
                "agent JSON response missing envelope key '{}'",
                key
            ));
        }
    }

    if response_config.get("schema_ref").and_then(Value::as_str) == Some("fugue.step_pattern.v1") {
        validate_step_pattern(
            response
                .get("payload")
                .and_then(|payload| payload.get("pattern"))
                .ok_or_else(|| "step pattern response missing payload.pattern".to_string())?,
        )?;
    }
    Ok(())
}

fn validate_step_pattern(pattern: &Value) -> Result<(), String> {
    let steps = pattern
        .as_array()
        .ok_or_else(|| "payload.pattern must be an array".to_string())?;
    if steps.is_empty() || steps.len() > 64 {
        return Err("payload.pattern length must be 1..=64".to_string());
    }
    for step in steps {
        let Some(object) = step.as_object() else {
            return Err("each pattern step must be an object".to_string());
        };
        match object.get("note") {
            Some(Value::Null) => {}
            Some(note) if whole_number::<i64>(note).is_ok() => {}
            _ => return Err("step.note must be an integer or null".to_string()),
        }
        match object.get("gate_length") {
            None | Some(Value::Null) => {}
            Some(gate) if (gate.as_f64()).is_some_and(|gate| (0.0..=1.0).contains(&gate)) => {}
            _ => return Err("step.gate_length must be a number between 0 and 1".to_string()),
        }
    }
    Ok(())
}

/// Applies validated JSON response fields to configured target controls. A
/// refusal is kept as `last_apply_error`.
///
/// Writes are explicit and opt-in. The agent never infers graph mutations
/// from model output; each write must name a source JSON path, destination
/// module, control key, and value type. Every mapping is read, and its value
/// checked against its control, before the first write, so one that is
/// refused writes nothing.
pub(super) fn apply_response(
    controls: &AgentControls,
    config: &Value,
    controller: &RuntimeController,
    response: &Value,
) -> Result<(), String> {
    let mappings = config.get("apply").and_then(Value::as_array);
    write_mapped(mappings.map_or(&[], Vec::as_slice), controller, response)
        .inspect_err(|refusal| set_string(controls, "last_apply_error", refusal))
}

fn write_mapped(
    mappings: &[Value],
    controller: &RuntimeController,
    response: &Value,
) -> Result<(), String> {
    let writes = (mappings.iter())
        .map(|mapping| planned_write(mapping, controller, response))
        .collect::<Result<Vec<_>, _>>()?;

    for (target, control, value) in writes {
        // An agent's applied response is a live gesture, not an authoring
        // change: it must not land in a saved document or advance the
        // daemon's revision. It ranks as an agent's write.
        let options = WriteOptions::performed(Source::Agent);
        let perform = ControlWriteIntent::Perform;
        let taken = (controller.snapshot).submit_control(target, control, value, perform, options);
        match taken {
            // A key pressed while the piece is paused is dropped, and the
            // rest of the response written.
            Ok(_) | Err(GraphCommandError::Paused(_)) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

/// The module, control and value one `apply` mapping writes.
fn planned_write<'a>(
    mapping: &'a Value,
    controller: &RuntimeController,
    response: &Value,
) -> Result<(&'a str, &'a str, ControlValue), String> {
    let text = |key: &str| mapping.get(key).and_then(Value::as_str);
    let required = |key: &str| text(key).ok_or_else(|| format!("apply mapping missing {key}"));
    let path = required("from")?;
    let target = required("to")?;
    let control = required("control")?;

    let value = get_path(response, path).ok_or_else(|| format!("apply path '{path}' not found"))?;
    let value = match text("type").unwrap_or("string") {
        "number" => {
            let number =
                (value.as_f64()).ok_or_else(|| format!("apply path '{path}' is not a number"))?;
            let bound = |key: &str| mapping.get(key).and_then(Value::as_f64);
            let number = bound("min").map_or(number, |min| number.max(min));
            let number = bound("max").map_or(number, |max| number.min(max)) as f32;
            if !number.is_finite() {
                return Err(format!("apply path '{path}' is too large a number"));
            }
            ControlValue::Number(number)
        }
        "bool" => ControlValue::Bool(
            (value.as_bool()).ok_or_else(|| format!("apply path '{path}' is not a bool"))?,
        ),
        "json_string" => ControlValue::String(value.to_string()),
        "string" => ControlValue::String(match value.as_str() {
            Some(text) => text.to_string(),
            None => value.to_string(),
        }),
        other => return Err(format!("unknown apply type '{other}'")),
    };

    let listed = (controller.snapshot)
        .list_controls(Some(target))
        .map_err(|err| err.to_string())?;
    if !(listed.iter().flat_map(|(_, controls)| controls)).any(|meta| meta.key == control) {
        return Err(format!("unknown apply control '{target}:{control}'"));
    }
    // Checked outside the directory's lock, as writes are made: a
    // scheduler's `schedule` resolves its targets against it.
    let surfaces = (controller.snapshot.control_surfaces.lock().unwrap()).clone();
    check_write(&surfaces, target, control, &value, false).map_err(|refusal| refusal.message)?;
    Ok((target, control, value))
}

#[cfg(test)]
#[path = "response_tests.rs"]
mod tests;
