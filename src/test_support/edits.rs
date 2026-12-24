//! The edits of a batch, as tests write them, and the bar one lands on.

use serde_json::Value;

use crate::rpc::{EditWhen, StructuralEdit};
use crate::ControlValue;

pub(crate) fn add(id: &str, module_type: &str, config: Value) -> StructuralEdit {
    StructuralEdit::AddModule {
        name: None,
        id: id.into(),
        module_type: module_type.into(),
        config,
    }
}

pub(crate) fn remove(id: &str) -> StructuralEdit {
    StructuralEdit::RemoveModule { id: id.into() }
}

pub(crate) fn connect(from: &str, from_port: &str, to: &str, to_port: &str) -> StructuralEdit {
    StructuralEdit::Connect {
        from: from.into(),
        from_port: from_port.into(),
        to: to.into(),
        to_port: to_port.into(),
    }
}

pub(crate) fn disconnect(from: &str, from_port: &str, to: &str, to_port: &str) -> StructuralEdit {
    StructuralEdit::Disconnect {
        from: from.into(),
        from_port: from_port.into(),
        to: to.into(),
        to_port: to_port.into(),
    }
}

pub(crate) fn set(module_id: &str, key: &str, value: impl Into<ControlValue>) -> StructuralEdit {
    StructuralEdit::SetControl {
        module_id: module_id.into(),
        key: key.into(),
        value: value.into(),
    }
}

/// The next downbeat, in bars of four.
pub(crate) fn next_bar() -> EditWhen {
    EditWhen::NextBar {
        beats_per_bar: Some(4.0),
        clock: None,
    }
}
