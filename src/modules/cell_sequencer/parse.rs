//! Reads a bank of cells, from config or from the text of a `cells` write.

use super::*;

/// `index` within a bank of `len` cells, 0 for an empty one.
pub(super) fn clamp_cell(index: usize, len: usize) -> usize {
    index.min(len.saturating_sub(1))
}

/// The bank a sequencer's `cells` config holds: an array of cells, or that
/// array as JSON text, the form a written `cells` control records.
pub(super) fn configured_bank(value: Option<&Value>) -> Result<Vec<Vec<Step>>, StepError> {
    match value {
        Some(Value::String(json)) => written_bank(json),
        other => parse_bank(other),
    }
}

/// The bank in the JSON text a `cells` write carries.
pub(crate) fn parse_bank_json(json: &str) -> Result<Vec<Vec<Step>>, String> {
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
    parse_bank(Some(&value))
}

/// Parses an array of cells; a refused number names its path
/// (`cells[1][3].note`). Absent, `null` or an unresolved asset reference is
/// an empty bank.
fn parse_bank(value: Option<&Value>) -> Result<Vec<Vec<Step>>, StepError> {
    let array = match value {
        Some(Value::Array(array)) => array,
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(value) if is_asset_reference(value) => return Ok(Vec::new()),
        Some(_) => return Err("cells must be an array of cells".into()),
    };

    if array.len() > MAX_CELLS {
        return Err(format!("cells may not contain more than {MAX_CELLS} cells").into());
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
