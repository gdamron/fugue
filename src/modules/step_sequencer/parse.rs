use super::*;
use crate::invention::load_warnings::{warn, Warning};
use crate::module_config::{finite_f32, whole_number, ConfigReader, NumberRefusal};
use serde_json::Value;
use std::fmt;

/// Why a step was refused: a number at a path within the step (`note`,
/// `grace[1]`, or empty for a bare number step), or the step's shape.
#[derive(Debug)]
pub(crate) enum StepError {
    Number(String, NumberRefusal),
    Shape(String),
}

impl StepError {
    /// The error as a refusal of the config of `reader`'s module type.
    pub(crate) fn refused_by(self, reader: &ConfigReader) -> Box<dyn std::error::Error> {
        match self {
            Self::Number(path, refusal) => reader.refuse(&path, refusal).into(),
            Self::Shape(message) => message.into(),
        }
    }
}

impl fmt::Display for StepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(path, refusal) if path.is_empty() => write!(f, "step {refusal}"),
            Self::Number(path, refusal) => write!(f, "'{path}' {refusal}"),
            Self::Shape(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StepError {}

impl From<&str> for StepError {
    fn from(message: &str) -> Self {
        Self::Shape(message.to_string())
    }
}

impl From<String> for StepError {
    fn from(message: String) -> Self {
        Self::Shape(message)
    }
}

/// The pattern a sequencer's `pattern` config holds: an array of steps, or
/// that array as JSON text, the form a written `pattern` control records. A
/// pattern too long for the sequencer plays its first steps, with a load
/// warning, so that a piece saved with one still loads.
pub(super) fn configured_pattern(value: Option<&Value>) -> Result<Vec<Step>, StepError> {
    let mut pattern = match value {
        Some(Value::String(json)) => pattern_in(json)?,
        other => parse_pattern(other, "pattern")?,
    };
    if pattern.len() > MAX_STEPS as usize {
        warn(Warning::new(format!(
            "step_sequencer config 'pattern' has {} steps, of which only the first {MAX_STEPS} \
             can play; a cell of a cell_sequencer holds up to {}",
            pattern.len(),
            crate::modules::cell_sequencer::MAX_STEPS,
        )));
        pattern.truncate(MAX_STEPS as usize);
    }
    Ok(pattern)
}

/// The pattern in the JSON text a `pattern` write carries.
pub(super) fn written_pattern(json: &str) -> Result<Vec<Step>, StepError> {
    let pattern = pattern_in(json)?;
    if pattern.len() > MAX_STEPS as usize {
        return Err(format!("pattern may not contain more than {MAX_STEPS} steps").into());
    }
    Ok(pattern)
}

fn pattern_in(json: &str) -> Result<Vec<Step>, StepError> {
    let value: Value = serde_json::from_str(json).map_err(|error| error.to_string())?;
    if !value.is_array() {
        return Err("pattern must be an array of steps".into());
    }
    parse_pattern(Some(&value), "pattern")
}

/// Whether `value` is an asset reference, as a config read before its assets
/// are resolved holds.
pub(crate) fn is_asset_reference(value: &Value) -> bool {
    value.get("$asset").is_some()
}

/// Parses an array of steps; a refused number names its path from `name`
/// (`pattern[3].note`). Absent, `null` or an unresolved asset reference is no
/// steps.
pub(crate) fn parse_pattern(value: Option<&Value>, name: &str) -> Result<Vec<Step>, StepError> {
    let array = match value {
        Some(Value::Array(array)) => array,
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(value) if is_asset_reference(value) => return Ok(Vec::new()),
        Some(_) => return Err(format!("{name} must be an array of steps").into()),
    };

    let mut pattern = Vec::with_capacity(array.len());

    for (index, step_value) in array.iter().enumerate() {
        let step = parse_step(step_value).map_err(|error| match error {
            StepError::Number(path, refusal) => {
                let dot = if path.is_empty() { "" } else { "." };
                StepError::Number(format!("{name}[{index}]{dot}{path}"), refusal)
            }
            shape => shape,
        })?;
        pattern.push(step);
    }

    Ok(pattern)
}

/// A step's optional number field: absent or `null` is `None`.
fn number_field<T>(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    read: impl Fn(&Value) -> Result<T, NumberRefusal>,
) -> Result<Option<T>, StepError> {
    obj.get(key)
        .filter(|value| !value.is_null())
        .map(|value| read(value).map_err(|refusal| StepError::Number(key.to_string(), refusal)))
        .transpose()
}

/// Parses a single step from JSON.
pub(crate) fn parse_step(value: &Value) -> Result<Step, StepError> {
    // Handle simple null as rest
    if value.is_null() {
        return Ok(Step::rest());
    }

    // Handle object format
    if let Some(obj) = value.as_object() {
        if let Some(key) = obj.keys().find(|key| !STEP_KEYS.contains(&key.as_str())) {
            return Err(format!(
                "unknown step field '{}' (expected one of: {})",
                key,
                STEP_KEYS.join(", ")
            )
            .into());
        }
        let held = match obj.get("held") {
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err("held must be a boolean".into()),
            None => false,
        };

        if held {
            if obj.keys().any(|key| key != "held") {
                return Err("held steps may only contain {\"held\": true}".into());
            }
            return Ok(Step::held());
        }

        let note = number_field(obj, "note", whole_number::<i8>)?;
        let gate_length = number_field(obj, "gate_length", finite_f32)?.map(|v| v.clamp(0.0, 1.0));
        let velocity = number_field(obj, "velocity", finite_f32)?.map(|v| v.clamp(0.0, 1.0));

        let grace = parse_grace(obj.get("grace"), note)?;

        return Ok(Step {
            note,
            gate_length,
            held: false,
            velocity,
            grace,
        });
    }

    // Handle a bare number as a note
    if value.is_number() {
        let note = whole_number::<i8>(value).map_err(|r| StepError::Number(String::new(), r))?;
        return Ok(Step::note(note));
    }

    Err(format!("Invalid step format: {:?}", value).into())
}

/// Parses the optional `grace` array on a note step. Absent, null, and empty
/// arrays all mean "no grace notes"; a non-empty chain requires a principal
/// note to resolve into.
fn parse_grace(value: Option<&Value>, note: Option<i8>) -> Result<GraceChain, StepError> {
    let items = match value {
        None | Some(Value::Null) => return Ok(GraceChain::default()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err("step.grace must be an array of integer offsets".into()),
    };

    if items.is_empty() {
        return Ok(GraceChain::default());
    }
    if note.is_none() {
        return Err("step.grace requires a principal note".into());
    }
    if items.len() > MAX_GRACE_NOTES {
        return Err(format!(
            "step.grace holds at most {} offsets (got {})",
            MAX_GRACE_NOTES,
            items.len()
        )
        .into());
    }

    let mut offsets = [0i8; MAX_GRACE_NOTES];
    for (index, item) in items.iter().enumerate() {
        offsets[index] = whole_number::<i8>(item)
            .map_err(|refusal| StepError::Number(format!("grace[{index}]"), refusal))?;
    }
    Ok(GraceChain::from_slice(&offsets[..items.len()])?)
}
