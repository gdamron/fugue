//! What `Module::controls`, `get_control` and `set_control` answer unless a
//! module says otherwise: its declared controls as `f32`s, for using a
//! module directly, outside any graph (tests, and code embedding one
//! module). A choice is its position, a boolean is 0 or 1.

use super::cells::apply_declared;
use super::declare::DeclKind;
use super::refusal::control_refused;
use super::request::RtValue;
use crate::{ControlMeta, Module};

const NONE_DECLARED: &str = "Module has no controls";

/// The module's declared controls, each with what it holds now; not its
/// payloads, which no number holds.
pub(crate) fn local_controls<M: Module + ?Sized>(module: &M) -> Vec<ControlMeta> {
    let Some((table, cells)) = module.declared() else {
        return Vec::new();
    };
    let mut metas = table.metas(|index| table.value(index, cells.load(index)?));
    metas.retain(|meta| !is_payload(table, &meta.key));
    metas
}

fn is_payload(table: &super::ControlTable, key: &str) -> bool {
    let decl = table.resolve(key).and_then(|index| table.decl(index));
    decl.is_some_and(|(decl, _)| decl.kind == DeclKind::Payload)
}

/// What `key` holds, as a number.
pub(crate) fn local_get<M: Module + ?Sized>(module: &M, key: &str) -> Result<f32, String> {
    let unknown = || format!("Unknown control: {key}");
    let (table, cells) = module.declared().ok_or(NONE_DECLARED)?;
    if is_payload(table, key) {
        return Err(unknown());
    }
    let index = table.resolve_present(key, |index| cells.load(index))?;
    Ok(match cells.load(index).ok_or_else(unknown)? {
        RtValue::F32(value) => value,
        RtValue::I32(value) => value as f32,
        RtValue::U32(value) => value as f32,
        RtValue::Bool(value) => f32::from(u8::from(value)),
    })
}

/// Sets `key` from a number, applied at once.
pub(crate) fn local_set<M: Module + ?Sized>(
    module: &mut M,
    key: &str,
    value: f32,
) -> Result<(), String> {
    let unknown = || format!("Unknown control: {key}");
    let (table, cells) = module.declared().ok_or(NONE_DECLARED)?;
    let index = table.resolve_present(key, |index| cells.load(index))?;
    let (decl, _) = table.decl(index).ok_or_else(unknown)?;
    // A number here is not what its module reads (a kit's `play` names a
    // slot by key, not by index): only its surface reads it.
    if decl.reader.is_some() {
        return Err(format!(
            "Control '{key}' is read by its module's own surface"
        ));
    }
    let held = number_held(decl.kind, value);
    let value = held.ok_or_else(|| format!("Control '{key}' cannot hold {value}"))?;
    apply_declared(module, index, value).map_err(|refusal| control_refused(key, refusal))
}

/// `value` as a control of `kind` holds it, or `None` where none does: a
/// fraction of a step, a choice past its options, any number for a payload.
fn number_held(kind: DeclKind, value: f32) -> Option<RtValue> {
    let whole = value.fract() == 0.0 && value.is_finite();
    Some(match kind {
        DeclKind::Number { .. } if value.is_finite() => RtValue::F32(value),
        DeclKind::Integer { .. } if whole => RtValue::I32(value as i32),
        DeclKind::Choice(options) if whole && value >= 0.0 && (value as usize) < options.len() => {
            RtValue::U32(value as u32)
        }
        DeclKind::Bool => RtValue::Bool(value != 0.0),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
