//! A control's value.

use serde::{Deserialize, Serialize};

use super::ControlKind;

/// A control's value: what a client writes to it and reads back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ControlValue {
    /// A number, whole ones included.
    Number(f32),
    /// A switch.
    Bool(bool),
    /// Text, a choice's option, or a larger value as JSON text.
    String(String),
}

impl ControlValue {
    /// The number, or an error for another kind.
    pub fn as_number(&self) -> Result<f32, String> {
        match self {
            Self::Number(value) => Ok(*value),
            _ => Err("Expected numeric control value".to_string()),
        }
    }

    /// The switch, or an error for another kind.
    pub fn as_bool(&self) -> Result<bool, String> {
        match self {
            Self::Bool(value) => Ok(*value),
            _ => Err("Expected boolean control value".to_string()),
        }
    }

    /// The text, or an error for another kind.
    pub fn as_string(&self) -> Result<&str, String> {
        match self {
            Self::String(value) => Ok(value),
            _ => Err("Expected string control value".to_string()),
        }
    }

    /// This value as `kind` takes it: some JSON clients send every value as
    /// text (`"0.74"`), or a bare number to a text control. A value `kind`
    /// cannot read passes through unchanged, for the control's setter to
    /// refuse.
    pub fn coerced_to(self, kind: &ControlKind) -> ControlValue {
        match kind {
            ControlKind::Number { .. } => match self {
                Self::String(value) => match value.trim().parse::<f32>() {
                    Ok(number) => Self::Number(number),
                    Err(_) => Self::String(value),
                },
                other => other,
            },
            ControlKind::Bool => match self {
                Self::String(value) => match value.trim() {
                    "true" => Self::Bool(true),
                    "false" => Self::Bool(false),
                    _ => Self::String(value),
                },
                other => other,
            },
            ControlKind::String { .. } => match self {
                Self::Number(value) => Self::String(value.to_string()),
                Self::Bool(value) => Self::String(value.to_string()),
                other => other,
            },
        }
    }
}

impl From<f32> for ControlValue {
    fn from(value: f32) -> Self {
        Self::Number(value)
    }
}

impl From<bool> for ControlValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<String> for ControlValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for ControlValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}
