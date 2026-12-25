//! What a control is, as clients list it, and builders for it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{ControlScale, ControlValue, ControlWidget, NumberHints};

/// What kind of value a control takes, and how an editor offers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub enum ControlKind {
    /// A number an editor offers from `min` to `max`, with optional
    /// [`NumberHints`] on how to show it (left out of the wire form when
    /// none is set).
    Number {
        min: f32,
        max: f32,
        #[serde(default, skip_serializing_if = "NumberHints::is_empty")]
        hints: NumberHints,
    },
    /// A switch, or an event when [`ControlMeta::event`] is set.
    Bool,
    /// Text.
    String {
        /// The options a choice takes; `None` for free text.
        options: Option<Vec<String>>,
    },
}

/// One control a module offers, as clients list it and editors show it.
///
/// # Example
///
/// ```rust,ignore
/// ControlMeta {
///     key: "attack".to_string(),
///     description: "Attack time in seconds".to_string(),
///     default: ControlValue::Number(0.01),
///     declared_default: None,
///     kind: ControlKind::Number { min: 0.0, max: 10.0, hints: NumberHints::default() },
///     read_only: false,
///     event: false,
///     label: None,
///     option_labels: Default::default(),
///     widget: None,
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ControlMeta {
    /// The control key (e.g., "attack", "level.0", "type")
    pub key: String,
    /// Human-readable description
    pub description: String,
    /// Default value: for a running control (one a module holds, listed or
    /// described), the value it holds (a development's exposed control, other
    /// than a payload, the value it was built at); for a control described
    /// from its type alone, the value it starts at. A module description or
    /// control listing leaves it out where the value is too large to carry
    /// and names the control in `values_omitted`; read without it, it is an
    /// empty text. The declared default is `declared_default` where given,
    /// else this; [`ControlMeta::declared`] reads it so.
    #[serde(default = "left_out_default")]
    pub default: ControlValue,
    /// The declared default: the value the control's type starts it at
    /// when a piece leaves it out (for a development, the value its
    /// definition starts it at), given only where it differs from
    /// `default`. The declared default is this where given, else `default`;
    /// [`ControlMeta::declared`] reads it so.
    ///
    /// Some controls declare none, and give none here: a payload (which no
    /// single value holds), text a reader or its host holds (a prompt, a
    /// status), and a read-only control (only its module writes it). For
    /// those, the rule above reads the value held: a client offering a
    /// reset needs its own rule for them, and a read-only control has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_default: Option<ControlValue>,
    /// Value constraints and editor hints
    pub kind: ControlKind,
    /// Whether only the module writes it, as it plays (a clock's position):
    /// editors show its value rather than offer to change it, and every
    /// write is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// Whether it is a one-shot (a reset, a trigger): a write fires it
    /// rather than setting a state, so editors never show it as a switch
    /// that holds a value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub event: bool,
    /// What a person reads for it ("Pulse width"), when its type declares
    /// a label that says more than [`tidy_key`](super::tidy_key) of its key, or the piece
    /// lists it to show with a label of its own (see
    /// [`crate::invention::shown_controls`]), which wins; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// For a choice, labels of its options by option ("lowpass": "Low-pass"),
    /// each only where it says more than the tidied option; a write still
    /// names the option.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub option_labels: BTreeMap<String, String>,
    /// The editor its type prefers for it; absent when it declares none,
    /// and editors choose by its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget: Option<ControlWidget>,
}

/// A listed default left out for its size, as read back.
fn left_out_default() -> ControlValue {
    ControlValue::String(String::new())
}

impl ControlMeta {
    /// A control with nothing more said of it.
    fn of(key: String, description: String, kind: ControlKind, default: ControlValue) -> Self {
        Self {
            key,
            description,
            default,
            declared_default: None,
            kind,
            read_only: false,
            event: false,
            label: None,
            option_labels: BTreeMap::new(),
            widget: None,
        }
    }

    /// Lists a number control within `min` to `max`, its declared default
    /// included; any other kind as it is.
    pub(crate) fn narrow(&mut self, (min, max): (f32, f32)) {
        if let ControlKind::Number { hints, .. } = &self.kind {
            let hints = hints.clone();
            self.kind = ControlKind::Number { min, max, hints };
            if let Some(ControlValue::Number(declared)) = &mut self.declared_default {
                *declared = declared.max(min).min(max);
            }
            if self.declared_default.as_ref() == Some(&self.default) {
                self.declared_default = None;
            }
        }
    }

    /// A number from 0 to 1, starting at 0: see [`Self::with_range`] and
    /// [`Self::with_default`].
    pub fn number(key: impl Into<String>, description: impl Into<String>) -> Self {
        let kind = ControlKind::Number {
            min: 0.0,
            max: 1.0,
            hints: NumberHints::default(),
        };
        Self::of(key.into(), description.into(), kind, 0.0.into())
    }

    /// The value its type starts the control at when a piece leaves it out:
    /// [`Self::declared_default`] where given, else [`Self::default`] (see
    /// both fields). For a control that declares none (a payload, text a
    /// host holds, a read-only control) this is the value it holds.
    pub fn declared(&self) -> &ControlValue {
        self.declared_default.as_ref().unwrap_or(&self.default)
    }

    /// Sets the range (min, max) for this control, keeping its hints.
    pub fn with_range(mut self, min: f32, max: f32) -> Self {
        let hints = match self.kind {
            ControlKind::Number { hints, .. } => hints,
            _ => NumberHints::default(),
        };
        self.kind = ControlKind::Number { min, max, hints };
        self
    }

    /// Sets the unit a number is shown in (`"Hz"`, `"s"`).
    pub fn with_unit(self, unit: impl Into<String>) -> Self {
        let unit = unit.into();
        self.with_hints(|hints| hints.unit = Some(unit))
    }

    /// Marks a number as shown on a log scale (frequencies, times). Its
    /// range must start above zero.
    pub fn with_log_scale(self) -> Self {
        self.with_hints(|hints| hints.scale = Some(ControlScale::Log))
    }

    /// Sets a number's keyboard step, in its unit.
    pub fn with_step(self, step: f32) -> Self {
        self.with_hints(|hints| hints.step = Some(step))
    }

    /// Sets how many decimal places a number shows.
    pub fn with_precision(self, precision: u8) -> Self {
        self.with_hints(|hints| hints.precision = Some(precision))
    }

    /// Edits a number's hints; other kinds have none, and are unchanged.
    fn with_hints(mut self, edit: impl FnOnce(&mut NumberHints)) -> Self {
        if let ControlKind::Number { hints, .. } = &mut self.kind {
            edit(hints);
        }
        self
    }

    /// Marks a control as written only by its module (a status, a playhead):
    /// it is listed read-only, and every write to it is refused.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Sets the default value for this control.
    pub fn with_default(mut self, default: impl Into<ControlValue>) -> Self {
        self.default = default.into();
        self
    }

    /// A switch starting at `default`.
    pub fn boolean(key: impl Into<String>, description: impl Into<String>, default: bool) -> Self {
        let kind = ControlKind::Bool;
        Self::of(key.into(), description.into(), kind, default.into())
    }

    /// Free text, starting empty: see [`Self::with_options`] for a choice.
    pub fn string(key: impl Into<String>, description: impl Into<String>) -> Self {
        let kind = ControlKind::String { options: None };
        Self::of(key.into(), description.into(), kind, "".into())
    }

    /// Sets the allowed values for a string control.
    pub fn with_options(mut self, options: Vec<String>) -> Self {
        let default_option = options.first().cloned().unwrap_or_else(String::new);
        self.kind = ControlKind::String {
            options: Some(options),
        };
        if !matches!(self.default, ControlValue::String(_)) {
            self.default = ControlValue::String(default_option);
        }
        self
    }
}
