//! The authoritative check of a `fugue.score.v1` document, on its JSON.

use serde_json::Value;

use super::SCORE_SCHEMA_V1;
use crate::modules::{MAX_GRACE_NOTES, STEP_KEYS};

/// Validates that `value` is a well-formed `fugue.score.v1` document.
///
/// This is the authoritative checker, operating directly on JSON so it can be
/// reused by importers and by the invention asset loader before any typed model
/// is constructed. Returns a human-readable error describing the first problem
/// found. Whatever it accepts, a [`Score`](super::Score) reads; `null` in an
/// optional field is the field left out.
pub fn validate_score(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "score must be a JSON object".to_string())?;
    refuse_unknown(object, SCORE_KEYS).map_err(|err| format!("score: {}", err))?;

    if let Some(schema) = object.get("schema").filter(|v| !v.is_null()) {
        match schema.as_str() {
            Some(SCORE_SCHEMA_V1) => {}
            Some(other) => {
                return Err(format!(
                    "unsupported score schema '{}', expected '{}'",
                    other, SCORE_SCHEMA_V1
                ))
            }
            None => return Err("score.schema must be a string".to_string()),
        }
    }

    for key in ["title", "composer", "key", "rhythm_grid"] {
        if let Some(field) = object.get(key) {
            if !field.is_null() && !field.is_string() {
                return Err(format!("score.{} must be a string", key));
            }
        }
    }

    if let Some(tempo) = object.get("tempo").filter(|v| !v.is_null()) {
        validate_bpm("score.tempo", tempo)?;
    }

    if let Some(tempo_map) = object.get("tempo_map").filter(|v| !v.is_null()) {
        validate_tempo_map(tempo_map)?;
    }

    if let Some(root) = object.get("root_note").filter(|v| !v.is_null()) {
        let root = root
            .as_i64()
            .ok_or_else(|| "score.root_note must be an integer".to_string())?;
        if !(0..=127).contains(&root) {
            return Err("score.root_note must be between 0 and 127".to_string());
        }
    }

    if let Some(time_signature) = object.get("time_signature").filter(|v| !v.is_null()) {
        validate_time_signature(time_signature)?;
    }

    let cells = object
        .get("cells")
        .filter(|v| !v.is_null())
        .ok_or_else(|| "score must contain a non-empty 'cells' array".to_string())?
        .as_array()
        .ok_or_else(|| "score.cells must be an array".to_string())?;
    if cells.is_empty() {
        return Err("score.cells must not be empty".to_string());
    }
    validate_lanes("cells", cells)?;

    if let Some(pedal) = object.get("pedal").filter(|v| !v.is_null()) {
        let lanes = pedal
            .as_array()
            .ok_or_else(|| "score.pedal must be an array of lanes".to_string())?;
        validate_lanes("pedal", lanes)?;
    }

    Ok(())
}

/// Validates each of `lanes`, the entries of the score's `field`: a
/// non-empty array of steps.
fn validate_lanes(field: &str, lanes: &[Value]) -> Result<(), String> {
    for (index, lane) in lanes.iter().enumerate() {
        let steps = lane
            .as_array()
            .ok_or_else(|| format!("score.{field}[{index}] must be an array of steps"))?;
        if steps.is_empty() {
            return Err(format!("score.{field}[{index}] must not be empty"));
        }
        for step in steps {
            validate_step(step).map_err(|err| format!("score.{field}[{index}]: {err}"))?;
        }
    }
    Ok(())
}

/// Validates a `tempo_map`: an array of `{ at_step, bpm }` entries ordered by
/// strictly ascending `at_step`, each with a finite positive `bpm`.
fn validate_tempo_map(value: &Value) -> Result<(), String> {
    let entries = value
        .as_array()
        .ok_or_else(|| "score.tempo_map must be an array".to_string())?;
    let mut previous: Option<u64> = None;
    for (index, entry) in entries.iter().enumerate() {
        let object = entry
            .as_object()
            .ok_or_else(|| format!("score.tempo_map[{}] must be an object", index))?;
        let at_step = object
            .get("at_step")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                format!(
                    "score.tempo_map[{}].at_step must be a non-negative integer",
                    index
                )
            })?;
        let bpm = object.get("bpm").unwrap_or(&Value::Null);
        validate_bpm(&format!("score.tempo_map[{index}].bpm"), bpm)?;
        if let Some(previous) = previous {
            if at_step <= previous {
                return Err(format!(
                    "score.tempo_map[{}].at_step ({}) must be greater than the previous entry ({})",
                    index, at_step, previous
                ));
            }
        }
        refuse_unknown(object, TEMPO_POINT_KEYS)
            .map_err(|err| format!("score.tempo_map[{}]: {}", index, err))?;
        if let Some(ramp) = object.get("ramp_steps").filter(|v| !v.is_null()) {
            let ramp = ramp.as_u64().ok_or_else(|| {
                format!(
                    "score.tempo_map[{}].ramp_steps must be a non-negative integer",
                    index
                )
            })?;
            if ramp < 1 {
                return Err(format!(
                    "score.tempo_map[{}].ramp_steps must be at least 1 step",
                    index
                ));
            }
        }
        previous = Some(at_step);
    }
    Ok(())
}

/// Validates `field`, a tempo: a number that is positive and finite as the
/// `f32` a [`Score`](super::Score) holds.
fn validate_bpm(field: &str, value: &Value) -> Result<(), String> {
    let bpm = value
        .as_f64()
        .ok_or_else(|| format!("{field} must be a number"))? as f32;
    if bpm > 0.0 && bpm.is_finite() {
        Ok(())
    } else {
        Err(format!("{field} must be a positive number"))
    }
}

fn validate_time_signature(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "score.time_signature must be an object".to_string())?;
    for key in ["beats_per_measure", "beat_unit"] {
        let field = object
            .get(key)
            .ok_or_else(|| format!("score.time_signature.{} is required", key))?;
        let number = field
            .as_u64()
            .ok_or_else(|| format!("score.time_signature.{} must be a positive integer", key))?;
        if number == 0 {
            return Err(format!(
                "score.time_signature.{} must be greater than 0",
                key
            ));
        }
        if number > u64::from(u32::MAX) {
            return Err(format!("score.time_signature.{key} is too large"));
        }
    }
    Ok(())
}

/// Validates a single step against the shape shared with the sequencers, its
/// keys [`STEP_KEYS`]. Accepts the three forms their parser accepts: `null` (rest),
/// a bare integer (note offset), or an object.
fn validate_step(value: &Value) -> Result<(), String> {
    if value.is_null() {
        return Ok(());
    }

    if let Some(note) = value.as_i64() {
        return check_note_range(note);
    }

    let object = value
        .as_object()
        .ok_or_else(|| "each step must be null, an integer, or an object".to_string())?;
    refuse_unknown(object, STEP_KEYS)?;

    // A held step continues the previous note and may carry nothing else.
    match object.get("held") {
        Some(Value::Bool(true)) => {
            if object.keys().any(|key| key != "held") {
                return Err("held steps may only contain {\"held\": true}".to_string());
            }
            return Ok(());
        }
        Some(Value::Bool(false)) | None => {}
        Some(_) => return Err("step.held must be a boolean".to_string()),
    }

    match object.get("note") {
        Some(Value::Null) | None => {}
        Some(Value::Number(number)) => {
            let note = number
                .as_i64()
                .ok_or_else(|| "step.note must be an integer or null".to_string())?;
            check_note_range(note)?;
        }
        Some(_) => return Err("step.note must be an integer or null".to_string()),
    }

    if let Some(gate) = object.get("gate_length").filter(|v| !v.is_null()) {
        let gate = gate
            .as_f64()
            .ok_or_else(|| "step.gate_length must be a number".to_string())?;
        if !(0.0..=1.0).contains(&gate) {
            return Err("step.gate_length must be between 0 and 1".to_string());
        }
    }

    if let Some(velocity) = object.get("velocity").filter(|v| !v.is_null()) {
        let velocity = velocity
            .as_f64()
            .ok_or_else(|| "step.velocity must be a number".to_string())?;
        if !(0.0..=1.0).contains(&velocity) {
            return Err("step.velocity must be between 0 and 1".to_string());
        }
    }

    if let Some(grace) = object.get("grace").filter(|v| !v.is_null()) {
        validate_grace(grace, object)?;
    }

    Ok(())
}

/// Validates a step's `grace` field: a non-empty array of at most
/// [`MAX_GRACE_NOTES`] integer offsets, only on note steps. The object form is
/// reserved so richer ornaments (`{"kind": "trill", ...}`) can be added later
/// without a schema break.
fn validate_grace(value: &Value, step: &serde_json::Map<String, Value>) -> Result<(), String> {
    if value.is_object() {
        return Err(
            "step.grace must be an array of integer offsets (the {\"kind\": ...} ornament \
             form is reserved for future ornament types)"
                .to_string(),
        );
    }
    let items = value
        .as_array()
        .ok_or_else(|| "step.grace must be an array of integer offsets".to_string())?;

    let has_note = matches!(step.get("note"), Some(Value::Number(_)));
    if !has_note {
        return Err("step.grace requires a principal note".to_string());
    }
    if items.is_empty() {
        return Err("step.grace must not be empty (omit the field instead)".to_string());
    }
    if items.len() > MAX_GRACE_NOTES {
        return Err(format!(
            "step.grace holds at most {} offsets (got {})",
            MAX_GRACE_NOTES,
            items.len()
        ));
    }
    for item in items {
        let offset = item
            .as_i64()
            .ok_or_else(|| "step.grace entries must be integers".to_string())?;
        if !(i8::MIN as i64..=i8::MAX as i64).contains(&offset) {
            return Err(format!(
                "step.grace offset {} out of range (must fit in -128..=127)",
                offset
            ));
        }
    }
    Ok(())
}

/// The keys a score document may carry.
const SCORE_KEYS: &[&str] = &[
    "schema",
    "title",
    "composer",
    "key",
    "tempo",
    "tempo_map",
    "time_signature",
    "root_note",
    "rhythm_grid",
    "cells",
    "pedal",
];

/// The keys a tempo-map point may carry.
const TEMPO_POINT_KEYS: &[&str] = &["at_step", "bpm", "ramp_steps"];

/// Refuses the first key of `object` that is not in `known`.
fn refuse_unknown(object: &serde_json::Map<String, Value>, known: &[&str]) -> Result<(), String> {
    match object.keys().find(|key| !known.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "unknown field '{}' (expected one of: {})",
            key,
            known.join(", ")
        )),
        None => Ok(()),
    }
}

/// Step note offsets are stored as `i8` by the sequencers, so they must fit.
fn check_note_range(note: i64) -> Result<(), String> {
    if (i8::MIN as i64..=i8::MAX as i64).contains(&note) {
        Ok(())
    } else {
        Err(format!(
            "step.note {} out of range (must fit in -128..=127)",
            note
        ))
    }
}
