//! A shown control as a document writes it: an entry naming a module's
//! control by both, or one declaring a control of the piece's own, which
//! names no module (see [`super::moves`]).

use serde::{Deserialize, Serialize};

use super::moves::PIECE;
use super::ShownControl;
use crate::invention::format::{partial_range, ControlRange};

/// One control a piece asks to show: a module's, or, with `moves`, one of
/// the piece's own that moves several settings at once.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename = "ShownControl")]
pub(super) struct Written {
    /// The module's id. Left out with `moves`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    module: Option<String>,
    /// The control's key.
    control: String,
    /// What a person reads for the control, in place of its type's label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// The range to hold it within, no wider than its module's own. With
    /// `moves`, the range a person sees: 0 to 1 when left out.
    #[serde(
        default,
        deserialize_with = "partial_range::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    range: Option<ControlRange>,
    /// Where a control with `moves` stands as the piece loads. Left out,
    /// it stands where its first setting puts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<f64>,
    /// The settings it moves together: the entry is then a control of the
    /// piece's own, reached as module `piece`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    moves: Option<Vec<ControlMove>>,
}

/// A setting a control of the piece's own moves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ControlMove {
    /// The setting's module.
    pub module: String,
    /// The setting's control key.
    pub control: String,
    /// Where the control's own lowest and highest land in the setting, in
    /// its units, with a straight line between. `min` may be above `max`.
    #[serde(
        default = "partial_range::unwritten",
        deserialize_with = "partial_range::deserialize_required"
    )]
    pub target_range: ControlRange,
}

impl TryFrom<Written> for ShownControl {
    type Error = String;

    fn try_from(written: Written) -> Result<Self, String> {
        let Written {
            module,
            control,
            label,
            range,
            value,
            moves,
        } = written;
        let module = match (module, &moves) {
            (Some(module), None) => module,
            (None, Some(_)) => PIECE.to_string(),
            (None, None) => return Err("missing field `module`".to_string()),
            (Some(module), Some(_)) => {
                return Err(format!(
                    "shown_controls entry {module}.{control}: an entry with `moves` is a control \
                     of the piece's own and names no `module`: leave `module` out"
                ))
            }
        };
        Ok(Self {
            module,
            control,
            label,
            range,
            value,
            moves,
        })
    }
}

impl From<ShownControl> for Written {
    fn from(entry: ShownControl) -> Self {
        let ShownControl {
            module,
            control,
            label,
            range,
            value,
            moves,
        } = entry;
        Self {
            module: moves.is_none().then_some(module),
            control,
            label,
            range,
            value,
            moves,
        }
    }
}
