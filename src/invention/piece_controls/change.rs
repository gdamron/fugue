//! What a change makes of the controls a piece declares of its own.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{start_of, PieceDeclared};
use crate::control_request::{ControlCells, ControlIndex, RtValue};
use crate::invention::directions::{changes, Direction};
use crate::invention::format::Invention;
use crate::invention::publish::SurfaceMap;
use crate::invention::shown_controls::moves::PIECE;
use crate::invention::shown_controls::{ControlMove, ShownControl};

/// The controls a piece declares of its own once a change commits, its
/// directions among them, and those the change starts anew.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct PieceChange {
    /// Every one of them, as `shown_controls` declares it.
    pub controls: Vec<ShownControl>,
    /// Every direction that has changes, as `directions` declares it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directions: Vec<Direction>,
    /// The clock the directions' beats are counted on, when the piece names
    /// one: its first otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_clock: Option<String>,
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
    /// What `document` declares, starting nothing anew.
    pub(crate) fn of(document: &Invention) -> Self {
        let own = document
            .shown_controls
            .iter()
            .filter(|entry| entry.is_own());
        let plays = document.directions.iter().filter(|each| each.plays());
        let directions: Vec<_> = plays.cloned().collect();
        let clock = || document.main_clock.clone();
        Self {
            controls: own.cloned().collect(),
            main_clock: (!directions.is_empty()).then(clock).flatten(),
            directions,
            ..Self::default()
        }
    }

    /// Whether it declares nothing.
    pub(crate) fn is_empty(&self) -> bool {
        self.controls.is_empty() && self.directions.is_empty()
    }

    /// The change from what `old` declares to what `new` does, a control it
    /// starts anew starting at `fresh`, which says too whether it is one of
    /// those `playing`: `None` when what plays stays as it is.
    pub(crate) fn between(
        old: &Self,
        mut new: Self,
        fresh: impl Fn(&ShownControl) -> Option<(f32, bool)>,
    ) -> Option<Self> {
        let restarts = |entry: &&ShownControl| {
            let mut before = old.controls.iter();
            let before = before.find(|before| before.control == entry.control);
            before.is_none_or(|before| before.value != entry.value)
        };
        for entry in new.controls.iter().filter(restarts) {
            if let Some((start, plays)) = fresh(entry) {
                new.starts.insert(entry.control.clone(), start);
                (new.playing).extend(plays.then(|| entry.control.clone()));
            }
        }
        let same = new.starts.is_empty() && old.plays_as(&new);
        (!same).then_some(new)
    }

    /// Whether what it declares plays as what `other` does: only what each
    /// is called, in words, and where it starts may differ.
    fn plays_as(&self, other: &Self) -> bool {
        plays_same(
            (&self.controls, &self.directions, &self.main_clock),
            (&other.controls, &other.directions, &other.main_clock),
        )
    }

    /// The controls (module, control) it starts anew.
    pub(crate) fn started(&self) -> impl Iterator<Item = (String, String)> + '_ {
        (self.starts.keys()).map(|key| (PIECE.to_string(), key.clone()))
    }

    /// Whether it drops the control `key`, or starts it anew.
    pub(crate) fn unsets(&self, key: &str) -> bool {
        let own = self.controls.iter().map(|own| &own.control);
        let mut keys = own.chain(self.directions.iter().map(|each| &each.control));
        self.starts.contains_key(key) || !keys.any(|each| each == key)
    }
}

/// A piece's own controls, its directions with changes and its main clock.
type Declares<'a> = (&'a [ShownControl], &'a [Direction], &'a Option<String>);

/// Whether `a` and `b` play the same (see [`PieceChange::plays_as`]).
fn plays_same(a: Declares<'_>, b: Declares<'_>) -> bool {
    let fires = |(a, b): (&Direction, &Direction)| {
        (&a.control, &a.changes, a.over_beats) == (&b.control, &b.changes, b.over_beats)
    };
    let directions = a.1.len() == b.1.len() && a.1.iter().zip(b.1).all(fires);
    same_declared(a.0, b.0) && directions && a.2 == b.2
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
    /// `previous` to where it stands there, held as it is there unless it
    /// starts anew. Allocation- and lock-free.
    pub(super) fn take_over(&self, declared: &PieceDeclared, previous: &ControlCells) {
        for &(control, was) in self.follows.iter().flatten() {
            if let Some(RtValue::F32(value)) = previous.load(was) {
                let value = RtValue::F32(declared.within(control, value));
                declared.cells.publish(control, value);
            }
            if !self.starts.iter().any(|(starts, ..)| *starts == control) {
                let holds = &declared.cells.holds;
                holds.follow(control, &previous.holds, was);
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
    /// What it declares, less each setting `surfaces` no longer has, and
    /// each control left with nothing to move or direction left with nothing
    /// to change: what the document keeps of them too (see
    /// `Invention::forget_shown`).
    pub(crate) fn kept(&self, has: impl Fn(&str, &str) -> bool) -> PieceChange {
        let mut controls = self.entries.clone();
        controls.retain_mut(|entry| {
            let moves = entry.moves.get_or_insert_default();
            moves.retain(|setting| has(&setting.module, &setting.control));
            !moves.is_empty()
        });
        let mut directions = self.directions.clone();
        directions.retain_mut(|direction| {
            (direction.changes).retain(|change| changes::kept(change, &controls, &has));
            direction.plays()
        });
        PieceChange {
            controls,
            directions,
            main_clock: self.main_clock.clone(),
            ..PieceChange::default()
        }
    }

    /// The settings its control `key` moves.
    pub(crate) fn moves(&self, key: &str) -> impl Iterator<Item = &ControlMove> {
        let own = self.entries.iter().find(|entry| entry.control == key);
        own.and_then(|own| own.moves.as_ref()).into_iter().flatten()
    }

    /// Whether it plays as `change` declares.
    pub(crate) fn declares(&self, change: &PieceChange) -> bool {
        plays_same(
            (&self.entries, &self.directions, &self.main_clock),
            (&change.controls, &change.directions, &change.main_clock),
        )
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
            let played = running.directions.iter().map(|each| {
                let listed = running.table.resolve(&each.control);
                let decl = listed.and_then(|control| running.table.decl(control));
                (
                    &each.control,
                    decl.is_some_and(|(decl, _)| decl.only_while_playing),
                )
            });
            let plays = (change.directions.iter()).map(|each| {
                (
                    &each.control,
                    super::firing::only_while_playing(each, surfaces),
                )
            });
            running.entries.len() == controls.len()
                && { paired }.all(|(a, b)| same_control(a, b))
                && played.eq(plays)
        };
        let mut follows = None;
        let declared = match running.filter(same) {
            Some(running) => Self::declaring(change, running.table.clone(), running.cells.clone()),
            None => {
                let was = |key: &str| running?.table.resolve(key);
                let stands = |key: &str| match running?.cells.load(was(key)?)? {
                    RtValue::F32(value) => Some(value),
                    _ => None,
                };
                let keys = controls.iter().map(|entry| &entry.control);
                let keys = keys.chain(change.directions.iter().map(|each| &each.control));
                // A direction by the name of a control that was is another.
                let own = running.map_or(0, |running| running.entries.len());
                let same = |(now, was): &(ControlIndex, ControlIndex)| {
                    (usize::from(now.0) < controls.len()) == (usize::from(was.0) < own)
                };
                let kept = (keys.enumerate())
                    .filter_map(|(now, key)| Some((ControlIndex(now as u16), was(key)?)))
                    .filter(same);
                follows = Some(kept.collect());
                Self::starting(change, surfaces, |entry| {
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
