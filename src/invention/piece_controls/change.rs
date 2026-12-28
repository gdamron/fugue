//! What a change makes of the controls a piece declares of its own.

use std::collections::{BTreeMap, BTreeSet};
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
    /// Those of them that start where their first setting puts them, which
    /// plays on: it may move until the change installs, so each then starts
    /// where that setting stands.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub playing: BTreeSet<String>,
}

impl PieceChange {
    /// The change from the list `old` to `new`, one it starts anew starting
    /// at `fresh`, which says too whether it is one of those `playing`:
    /// `None` when what plays stays as it is.
    pub(crate) fn between(
        old: &[ShownControl],
        new: &[ShownControl],
        fresh: impl Fn(&ShownControl) -> Option<(f32, bool)>,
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
        let (mut starts, mut playing) = (BTreeMap::new(), BTreeSet::new());
        for entry in controls.iter().filter(restarts) {
            if let Some((start, plays)) = fresh(entry) {
                starts.insert(entry.control.clone(), start);
                playing.extend(plays.then(|| entry.control.clone()));
            }
        }
        let same = same_declared(&old, &controls) && starts.is_empty();
        (!same).then_some(Self {
            controls,
            starts,
            playing,
        })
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
    /// Those that start anew, where, and whether that is where their first
    /// setting puts them (see [`PieceChange::playing`]).
    pub(super) starts: Vec<(ControlIndex, f32, bool)>,
    /// On new cells, those that were among the running ones: where each is,
    /// then where it was. `None` on the running cells.
    follows: Option<Vec<(ControlIndex, ControlIndex)>>,
}

impl Arriving {
    /// Brings each control of `declared` that was among those on the cells
    /// `previous` to where it stands there. Allocation- and lock-free.
    pub(super) fn take_over(&self, declared: &PieceDeclared, previous: &ControlCells) {
        for &(control, was) in self.follows.iter().flatten() {
            if let Some(RtValue::F32(value)) = previous.load(was) {
                let value = RtValue::F32(declared.within(control, value));
                declared.cells.publish(control, value);
            }
        }
    }

    /// Where the control that was `was` is now; `None` once it is gone.
    /// Allocation- and lock-free.
    pub(super) fn follow(&self, was: ControlIndex) -> Option<ControlIndex> {
        let Some(follows) = &self.follows else {
            return Some(was);
        };
        let found = follows.iter().find(|(_, before)| *before == was);
        found.map(|(now, _)| *now)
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
        change: &PieceChange,
        surfaces: &SurfaceMap,
    ) -> (Self, Arriving) {
        let PieceChange {
            controls, starts, ..
        } = change;
        let same = |running: &&Self| {
            let paired = running.entries.iter().zip(controls);
            running.entries.len() == controls.len() && { paired }.all(|(a, b)| same_control(a, b))
        };
        let mut follows = None;
        let declared = match running.filter(same) {
            Some(running) => Self {
                entries: controls.clone(),
                table: running.table.clone(),
                cells: running.cells.clone(),
            },
            None => {
                let was = |key: &str| running?.table.resolve(key);
                let stands = |key: &str| match running?.cells.load(was(key)?)? {
                    RtValue::F32(value) => Some(value),
                    _ => None,
                };
                let indexed = controls.iter().enumerate();
                let kept = indexed.filter_map(|(now, entry)| {
                    Some((ControlIndex(now as u16), was(&entry.control)?))
                });
                follows = Some(kept.collect());
                Self::starting(controls.clone(), |entry| {
                    (starts.get(&entry.control).copied())
                        .or_else(|| stands(&entry.control))
                        .unwrap_or_else(|| start_of(entry, surfaces))
                })
            }
        };
        let start = |(key, start): (&String, &f32)| {
            let control = declared.table.resolve(key)?;
            Some((control, *start, change.playing.contains(key)))
        };
        let starts = starts.iter().filter_map(start).collect();
        (declared, Arriving { starts, follows })
    }
}

#[cfg(test)]
#[path = "change_tests.rs"]
mod tests;
