//! Values between clients and a table: a write coerced to what its control's
//! kind carries, that value as its module will hold it, and what the controls
//! hold as clients read and list it.

use serde_json::Value;

use super::{integer_domain, ControlDecl, ControlTable, DeclKind, Writer};
use crate::control_request::request::{ControlIndex, RtValue};
use crate::module_config::whole_number_in;
use crate::traits::check_finite;
use crate::{ControlMeta, ControlValue};

impl ControlDecl {
    /// Coerces a write into the value its kind carries, refusing what the
    /// kind cannot hold. Read-only controls refuse every write.
    pub(crate) fn coerce(&self, value: &ControlValue) -> Result<RtValue, String> {
        let decl = self;
        let key = decl.key.as_ref();
        if decl.writer == Writer::Telemetry {
            return Err(format!("Control '{key}' is read-only"));
        }
        if decl.reader.is_some() {
            return Err(format!(
                "Control '{key}' is read by its module's own surface"
            ));
        }
        let text = match value {
            ControlValue::String(text) => Some(text.trim()),
            _ => None,
        };
        match decl.kind {
            DeclKind::Number { .. } => {
                let number = match (value, text) {
                    (ControlValue::Number(number), _) => *number,
                    (_, Some(text)) => text
                        .parse::<f32>()
                        .map_err(|_| "Expected numeric control value".to_string())?,
                    _ => value.as_number()?,
                };
                check_finite(key, number)?;
                Ok(RtValue::F32(number))
            }
            DeclKind::Integer { min, max } => {
                let number = match (value, text) {
                    (_, Some(text)) => text.parse::<f64>().ok(),
                    (ControlValue::Number(number), _) => Some(f64::from(*number)),
                    _ => None,
                };
                let json = number
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number);
                let json = json.ok_or("Expected numeric control value")?;
                let (low, high) = integer_domain(min, max, decl.clamp);
                whole_number_in::<i32>(&json, i128::from(low), i128::from(high))
                    .map(RtValue::I32)
                    .map_err(|refusal| format!("Control '{key}' {refusal}"))
            }
            DeclKind::Bool => {
                let flag = match (value, text) {
                    (ControlValue::Bool(flag), _) => *flag,
                    (_, Some("true")) => true,
                    (_, Some("false")) => false,
                    _ => value.as_bool()?,
                };
                Ok(RtValue::Bool(flag))
            }
            DeclKind::Choice(options) => {
                let Some(text) = text else {
                    return Err("Expected string control value".to_string());
                };
                let spelled = decl
                    .spellings
                    .iter()
                    .find(|(alias, _)| alias.eq_ignore_ascii_case(text));
                let text = spelled.map_or(text, |(_, option)| option);
                options
                    .iter()
                    .position(|option| option.eq_ignore_ascii_case(text))
                    .map(|position| RtValue::U32(position as u32))
                    .ok_or_else(|| {
                        format!("Control '{key}' expects one of {options:?}, got '{text}'")
                    })
            }
            DeclKind::Payload => Err(format!("Control '{key}' takes a payload, not a value")),
        }
    }
}

impl ControlTable {
    /// Coerces a write to `index` into the value its kind carries (see
    /// [`ControlDecl::coerce`]).
    pub(crate) fn coerce(
        &self,
        index: ControlIndex,
        value: &ControlValue,
    ) -> Result<RtValue, String> {
        let (decl, _) = self.decl(index).ok_or("Unknown control")?;
        decl.coerce(value)
    }

    /// `value`, held by `index`, as clients read it: a choice by name.
    /// `None` for a payload, which no scalar holds.
    pub(crate) fn value(&self, index: ControlIndex, value: RtValue) -> Option<ControlValue> {
        let (decl, _) = self.decl(index)?;
        if decl.reader.is_some() {
            return Some(ControlValue::String(String::new()));
        }
        Some(match (decl.kind, value) {
            (DeclKind::Payload, _) => return None,
            (DeclKind::Choice(options), RtValue::U32(position)) => {
                ControlValue::String(options.get(position as usize)?.to_string())
            }
            (_, RtValue::F32(number)) => ControlValue::Number(number),
            (_, RtValue::I32(number)) => ControlValue::Number(number as f32),
            (_, RtValue::U32(number)) => ControlValue::Number(number as f32),
            (_, RtValue::Bool(flag)) => ControlValue::Bool(flag),
        })
    }

    /// Every declared control as clients list it, each with `current(index)`
    /// as its default (what describe shows: the value it holds now), or its
    /// declared default when `current` has none; the declared default is
    /// also given apart, when it differs from that (a payload, text a reader
    /// holds, and a read-only control declare none). Runs on the control
    /// thread, as a module is listed or described.
    pub(crate) fn metas(
        &self,
        current: impl Fn(ControlIndex) -> Option<ControlValue>,
    ) -> Vec<ControlMeta> {
        (0..self.len())
            .filter_map(|index| {
                let index = ControlIndex(index as u16);
                let (decl, position) = self.decl(index)?;
                if decl.part.is_some() {
                    return None;
                }
                if let Some(count) = decl.listed_below {
                    let count = self.resolve(count).and_then(&current);
                    if count.is_some_and(|count| {
                        count.as_number().is_ok_and(|n| f32::from(position) >= n)
                    }) {
                        return None;
                    }
                }
                let kind = decl.listed_kind();
                let declared = self.value(index, decl.default);
                let default = current(index)
                    .or_else(|| declared.clone())
                    .unwrap_or_else(|| ControlValue::String(String::new()));
                // Text a reader holds (a payload shown as text) declares no
                // value of its own, as a payload declares none; nor does a
                // control only its module writes, which nothing resets.
                let declared_default = declared
                    .filter(|_| decl.reader.is_none() && decl.writer != Writer::Telemetry)
                    .filter(|declared| *declared != default);
                let key = self.key(index)?;
                Some(ControlMeta {
                    label: decl.listed_label(&key, position),
                    option_labels: decl.listed_option_labels(),
                    widget: decl.widget,
                    key,
                    description: decl.description.to_string(),
                    default,
                    declared_default,
                    kind,
                    read_only: decl.writer == Writer::Telemetry,
                    event: decl.event,
                })
            })
            .collect()
    }
}

/// `value` as a number control holds it: truncated when `whole`, then
/// clamped to `clamp`.
#[inline]
pub(in crate::control_request) fn held_number(
    value: f32,
    whole: bool,
    clamp: Option<(f32, f32)>,
) -> f32 {
    let value = if whole { value.trunc() } else { value };
    clamp.map_or(value, |(min, max)| value.max(min).min(max))
}

impl ControlDecl {
    /// `value` clamped (and truncated) as declared, which is how the module
    /// keeps it.
    #[inline]
    pub(crate) fn held(&self, value: RtValue) -> RtValue {
        match (self.kind, value) {
            (DeclKind::Number { .. }, RtValue::F32(value)) => {
                RtValue::F32(held_number(value, self.whole, self.clamp))
            }
            (DeclKind::Integer { min, max }, RtValue::I32(value)) if self.clamp.is_some() => {
                RtValue::I32(value.clamp(min, max))
            }
            _ => value,
        }
    }
}
