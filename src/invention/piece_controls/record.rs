//! What a write to one of the piece's own controls leaves on the control
//! side: in the document when it is authored, and among the controls
//! written as performances when it is not. Either way it counts as one
//! write to the control and one to each setting it moved.

use super::{map_of, within};
use crate::invention::authored_document::control_json;
use crate::invention::format::Invention;
use crate::invention::shown_controls::moves::PIECE;
use crate::invention::shown_controls::ShownControl;
use crate::invention::state::RuntimeState;
use crate::ControlValue;

/// The entry of `shown` declaring control `key` of module `id`, when it is
/// one of the piece's own.
pub(crate) fn own_control<'a>(
    shown: &'a [ShownControl],
    id: &str,
    key: &str,
) -> Option<&'a ShownControl> {
    let declares = |entry: &&ShownControl| entry.is_own() && entry.control == key;
    (id == PIECE).then(|| shown.iter().find(declares))?
}

impl Invention {
    /// [`own_control`] of the ones it declares.
    pub(crate) fn own_control(&self, id: &str, key: &str) -> Option<&ShownControl> {
        own_control(&self.shown_controls, id, key)
    }
}

/// What a write to one of the piece's own controls did, to be recorded.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OwnMove {
    /// Whether the control still stands where the write put it.
    pub(crate) stands: bool,
    /// Each setting it moved (module, control) and where to.
    pub(crate) settings: Vec<(String, String, ControlValue)>,
}

impl OwnMove {
    /// What writing `value` to the control `entry` declares does.
    pub(crate) fn of(entry: &ShownControl, value: &ControlValue) -> Self {
        let to = value.as_number().ok().map(|value| within(entry, value));
        let settings = entry.moves.iter().flatten().filter_map(|setting| {
            let value = map_of(entry, setting).forward(to?);
            let (module, control) = (setting.module.clone(), setting.control.clone());
            Some((module, control, ControlValue::Number(value)))
        });
        Self {
            stands: true,
            settings: settings.collect(),
        }
    }
}

impl RuntimeState {
    /// Records an authored write as it applies, with nothing between them:
    /// [`Self::record_authored_control`], and for a control of the piece's
    /// own the same for each setting it moved, so a load, which moves
    /// nothing, starts them as they stood.
    pub(crate) fn record_authored_write(&mut self, id: &str, key: &str, value: &ControlValue) {
        let own = (self.document.as_ref()).and_then(|document| document.own_control(id, key));
        let moved = own.map(|entry| OwnMove::of(entry, value));
        self.record_authored_control(id, key, value);
        for (id, key, value) in moved.into_iter().flat_map(|moved| moved.settings) {
            self.record_authored_control(&id, &key, &value);
        }
    }

    /// Has the entry of the piece's own control `key` say it stands at
    /// `value`. Returns whether the piece has that control.
    pub(crate) fn record_own_value(&mut self, id: &str, key: &str, value: &ControlValue) -> bool {
        let entries = self.document.iter_mut();
        let own = (entries.flat_map(|document| &mut document.shown_controls))
            .find(|entry| id == PIECE && entry.is_own() && entry.control == key);
        let Some(entry) = own else {
            return false;
        };
        if let Ok(value) = value.as_number() {
            let value = ControlValue::Number(within(entry, value));
            entry.value = control_json(&value).as_f64();
        }
        true
    }

    /// Notes a write performed on control `key` of module `id`.
    pub(crate) fn mark_performed(&mut self, id: &str, key: &str) {
        self.performed.mark(id, key);
        let own = (self.document.as_ref()).and_then(|document| document.own_control(id, key));
        for setting in own.and_then(|own| own.moves.as_ref()).into_iter().flatten() {
            self.performed.mark(&setting.module, &setting.control);
        }
    }

    /// Notes as performed what the direction `key` changes, fired on module
    /// `id`; nothing for any other control.
    pub(crate) fn mark_fired(&mut self, id: &str, key: &str) {
        let directions = (self.document.iter()).flat_map(|document| &document.directions);
        let changes: Vec<_> = (directions.filter(|each| id == PIECE && each.control == key))
            .flat_map(|direction| &direction.changes)
            .map(|change| (change.module.clone(), change.control.clone()))
            .collect();
        for (module, control) in changes {
            self.mark_performed(&module, &control);
        }
    }
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
