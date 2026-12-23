use super::*;

pub(super) fn normalize_sequence_index(index: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        index.min(len - 1)
    }
}

/// The bank a sequencer's `cells` config holds: an array of cells, or that
/// array as JSON text, the form a written `cells` control records.
pub(super) fn configured_bank(value: Option<&Value>) -> Result<Vec<Vec<Step>>, StepError> {
    match value {
        Some(Value::String(json)) => written_bank(json),
        other => parse_sequence_bank(other),
    }
}

/// The bank in the JSON text a `cells` write carries.
pub(crate) fn parse_sequence_bank_json(json: &str) -> Result<Vec<Vec<Step>>, String> {
    written_bank(json).map_err(|error| error.to_string())
}

fn written_bank(json: &str) -> Result<Vec<Vec<Step>>, StepError> {
    let value: Value = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let Some(cells) = value.as_array() else {
        return Err("cells must be an array of cells".into());
    };
    if let Some(index) = cells.iter().position(Value::is_object) {
        return Err(format!("cells[{index}] must be an array of steps").into());
    }
    parse_sequence_bank(Some(&value))
}

/// Parses an array of cells; a refused number names its path
/// (`cells[1][3].note`). Absent, `null` or an object is an empty bank: an
/// object is an asset reference in a config read before its assets are
/// resolved.
fn parse_sequence_bank(value: Option<&Value>) -> Result<Vec<Vec<Step>>, StepError> {
    let array = match value {
        Some(Value::Array(array)) => array,
        None | Some(Value::Null | Value::Object(_)) => return Ok(Vec::new()),
        Some(_) => return Err("cells must be an array of cells".into()),
    };

    if array.len() > MAX_SEQUENCES {
        return Err(format!("cells may not contain more than {MAX_SEQUENCES} cells").into());
    }

    let mut bank = Vec::with_capacity(array.len());
    for (index, cell) in array.iter().enumerate() {
        let steps = parse_pattern(Some(cell), &format!("cells[{index}]"))?;
        if steps.len() > MAX_STEPS {
            return Err(format!("each cell may not contain more than {MAX_STEPS} steps").into());
        }
        bank.push(steps);
    }

    Ok(bank)
}
