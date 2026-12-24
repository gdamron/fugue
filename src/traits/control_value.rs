//! A control's value.

use serde::{Deserialize, Serialize};

use super::ControlKind;

/// Runtime value for a module control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ControlValue {
    Number(f32),
    Bool(bool),
    String(String),
}

impl ControlValue {
    pub fn as_number(&self) -> Result<f32, String> {
        match self {
            Self::Number(value) => Ok(*value),
            _ => Err("Expected numeric control value".to_string()),
        }
    }

    pub fn as_bool(&self) -> Result<bool, String> {
        match self {
            Self::Bool(value) => Ok(*value),
            _ => Err("Expected boolean control value".to_string()),
        }
    }

    pub fn as_string(&self) -> Result<&str, String> {
        match self {
            Self::String(value) => Ok(value),
            _ => Err("Expected string control value".to_string()),
        }
    }

    /// Best-effort coercion of this value to the shape declared by `kind`.
    ///
    /// MCP clients (and other JSON front-ends) sometimes deliver every control
    /// value as a string — a numeric control receives `"0.74"` rather than
    /// `0.74` — or hand a bare number to a string control. Coercing against the
    /// control's own declared kind lets those writes land without guessing:
    /// the kind states exactly what the control expects. Values that already
    /// match the kind, or that cannot represent it (e.g. a non-numeric string
    /// for a number control), pass through unchanged so the module setter stays
    /// the single source of validation errors.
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
