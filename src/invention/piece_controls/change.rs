//! What a change makes of the controls a piece declares of its own.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{start_of, PieceDeclared};
use crate::control_request::{ControlCells, ControlIndex, RtValue};
use crate::invention::publish::SurfaceMap;
use crate::invention::shown_controls::moves::PIECE;
use crate::invention::shown_controls::{ControlMove, ShownControl};

/// The controls a piece declares of its own once a change commits, and
/// those the change starts anew.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct PieceChange {
    /// Every one of them, as `shown_controls` declares it.
    pub controls: Vec<ShownControl>,
    /// Where each it adds, or whose `value` it changes, starts: no setting
    /// moves with it. The rest stay where they stand.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub starts: BTreeMap<String, f32>,
}

impl PieceChange {
    /// The change from the list `old` to `new`, one it starts anew starting
    /// at `fresh`: `None` when what plays stays as it is.
    pub(crate) fn between(
        old: &[ShownControl],
        new: &[ShownControl],
        fresh: impl Fn(&ShownControl) -> Option<f32>,
    ) -> Option<Self> {
        let own = |list: &[ShownControl]| -> Vec<_> {
            list.iter()
                .filter(|entry| entry.is_own())
                .cloned()
                .collect()
        };
        let (old, controls) = (own(old), own(new));
        let restarts = |entry: &&ShownControl| {
            let before = old.iter().find(|before| before.control == entry.control);
            before.is_none_or(|before| before.value != entry.value)
        };
        let starts: BTreeMap<_, _> = (controls.iter().filter(restarts))
            .filter_map(|entry| Some((entry.control.clone(), fresh(entry)?)))
            .collect();
        let same = same_declared(&old, &controls) && starts.is_empty();
        (!same).then_some(Self { controls, starts })
    }

    /// The controls (module, control) it starts anew.
    pub(crate) fn started(&self) -> impl Iterator<Item = (String, String)> + '_ {
        (self.starts.keys()).map(|key| (PIECE.to_string(), key.clone()))
    }

    /// Whether it drops the control `key`, or starts it anew.
    pub(crate) fn unsets(&self, key: &str) -> bool {
        self.starts.contains_key(key) || !self.controls.iter().any(|own| own.control == key)
    }
}

/// Whether two lists of a piece's own controls play the same: only what
/// each is called and where it starts may differ.
fn same_declared(a: &[ShownControl], b: &[ShownControl]) -> bool {
    a.len() == b.len() && (a.iter().zip(b)).all(|(a, b)| same_control(a, b) && a.moves == b.moves)
}

/// Whether `a` and `b` are one control, running over the same range.
fn same_control(a: &ShownControl, b: &ShownControl) -> bool {
    a.control == b.control && a.own_range() == b.own_range()
}

/// How the controls a change leaves come to stand where they do, on the
/// audio thread as it installs.
#[derive(Clone, Debug, Default)]
pub(crate) struct Arriving {
    /// Those that start anew on the cells that play on, and where.
    starts: Vec<(ControlIndex, f32)>,
    /// Those on new cells that go on from where one of the running cells
    /// stands: theirs, then the running one's.
    follows: Vec<(ControlIndex, ControlIndex)>,
}

impl Arriving {
    /// Brings `declared` to where its controls stand, taking over from the
    /// cells `previous`, and returns whether those play on. Allocation- and
    /// lock-free.
    pub(super) fn take_over(&self, declared: &PieceDeclared, previous: &ControlCells) -> bool {
        let cells = &*declared.cells;
        for &(control, start) in &self.starts {
            cells.publish(control, RtValue::F32(start));
        }
        for &(control, was) in &self.follows {
            if let Some(RtValue::F32(value)) = previous.load(was) {
                cells.publish(control, RtValue::F32(declared.within(control, value)));
            }
        }
        std::ptr::eq(cells, previous)
    }
}

impl PieceDeclared {
    /// Its entries, less each setting `surfaces` no longer has, and each
    /// control left with nothing to move: what the document keeps of them
    /// too (see `Invention::forget_shown`).
    pub(crate) fn kept(&self, has: impl Fn(&str, &str) -> bool) -> Vec<ShownControl> {
        let mut entries = self.entries.clone();
        entries.retain_mut(|entry| {
            let moves = entry.moves.get_or_insert_default();
            moves.retain(|setting| has(&setting.module, &setting.control));
            !moves.is_empty()
        });
        entries
    }

    /// The settings its control `key` moves.
    pub(crate) fn moves(&self, key: &str) -> impl Iterator<Item = &ControlMove> {
        let own = self.entries.iter().find(|entry| entry.control == key);
        own.and_then(|own| own.moves.as_ref()).into_iter().flatten()
    }

    /// Whether it plays as `controls` declares.
    pub(crate) fn declares(&self, controls: &[ShownControl]) -> bool {
        same_declared(&self.entries, controls)
    }

    /// Whether `other` is on the same cells.
    pub(crate) fn shares(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cells, &other.cells)
    }

    /// What `change` leaves in place of `self`, beside the modules
    /// `surfaces` reads: on the same cells as long as it is the same
    /// controls, whatever each moves.
    pub(crate) fn changed(
        running: Option<&Self>,
        PieceChange { controls, starts }: &PieceChange,
        surfaces: &SurfaceMap,
    ) -> (Self, Arriving) {
        let mut arriving = Arriving::default();
        let same = |running: &&Self| {
            let paired = running.entries.iter().zip(controls);
            running.entries.len() == controls.len() && { paired }.all(|(a, b)| same_control(a, b))
        };
        if let Some(running) = running.filter(same) {
            let start = |(key, value): (&String, &f32)| Some((running.table.resolve(key)?, *value));
            arriving.starts = starts.iter().filter_map(start).collect();
            let declared = Self {
                entries: controls.clone(),
                table: running.table.clone(),
                cells: running.cells.clone(),
            };
            return (declared, arriving);
        }
        let stands = |key: &str| {
            let running = running.filter(|_| !starts.contains_key(key))?;
            let control = running.table.resolve(key)?;
            match running.cells.load(control)? {
                RtValue::F32(value) => Some((control, value)),
                _ => None,
            }
        };
        for (n, entry) in controls.iter().enumerate() {
            if let Some((was, _)) = stands(&entry.control) {
                arriving.follows.push((ControlIndex(n as u16), was));
            }
        }
        let declared = Self::starting(controls.clone(), |entry| {
            (starts.get(&entry.control).copied())
                .or_else(|| stands(&entry.control).map(|(_, value)| value))
                .unwrap_or_else(|| start_of(entry, surfaces))
        });
        (declared, arriving)
    }
}

#[cfg(test)]
#[path = "change_tests.rs"]
mod tests;
