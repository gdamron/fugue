//! A piece's directions as they play: each that has changes is an event
//! control beside the piece's own, and firing it changes its settings.
//!
//! Applying the write, the piece's controls note which fired, and the graph
//! makes the changes at the same sample (`SignalGraph::written`). What is
//! random is drawn as it is read there, from one generator the piece's
//! controls keep, so a render under a seed picks the same values each time.

use std::cell::Cell;

use super::PieceDeclared;
use crate::control_request::{ControlIndex, ControlTarget, RtValue};
use crate::dsp::Rng;
use crate::invention::directions::changes::{goal, Goal};
use crate::invention::directions::{Direction, DirectionChange};
use crate::invention::publish::SurfaceMap;
use crate::invention::seeding::{entropy, within_module};
use crate::invention::shown_controls::moves::PIECE;
use crate::invention::shown_controls::ShownControl;

/// One setting a direction changes, found on one graph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Change {
    /// Its module, or `None` for one of the piece's own controls, beside the
    /// direction.
    module: Option<usize>,
    control: ControlIndex,
    pub(crate) goal: Goal,
}

impl Change {
    /// The setting, for a direction fired as `fired`.
    pub(crate) fn target(&self, fired: &ControlTarget) -> ControlTarget {
        ControlTarget {
            module_idx: self.module.unwrap_or(fired.module_idx),
            control: self.control,
            ..*fired
        }
    }
}

/// What the directions of one piece change, found on one graph.
#[derive(Default)]
pub(super) struct Firing {
    directions: Vec<Fires>,
    /// The one just fired, until the graph takes it.
    fired: Cell<Option<ControlIndex>>,
    /// Draws what is random, when any is.
    rng: Option<Rng>,
}

/// What firing one direction does.
struct Fires {
    changes: Vec<Change>,
    /// The beats its numbers glide over.
    beats: Option<f64>,
    /// Every module it writes, each once: its settings' and those its
    /// changes to the piece's own controls move.
    modules: Vec<usize>,
}

impl Firing {
    /// `declared`'s directions on the graph whose modules are in the order
    /// `index_of` gives and whose controls `surfaces` reads, `moved` giving
    /// the modules each of the piece's own controls moves a setting of. A
    /// setting not found there is not changed.
    pub(super) fn on(
        declared: &PieceDeclared,
        index_of: impl Fn(&str) -> Option<usize>,
        surfaces: &SurfaceMap,
        moved: impl Fn(ControlIndex) -> Vec<usize>,
    ) -> Self {
        let find = |change: &DirectionChange| {
            if change.module == PIECE {
                let control = declared.table.resolve(&change.control)?;
                let (decl, _) = declared.table.decl(control)?;
                let goal = goal(change, decl, None).ok()?;
                let module = None;
                return Some(Change {
                    module,
                    control,
                    goal,
                });
            }
            let found = surfaces.get(&change.module)?.declaration(&change.control)?;
            Some(Change {
                module: Some(index_of(&change.module)?),
                control: found.index,
                goal: goal(change, &found.decl, found.narrowed).ok()?,
            })
        };
        let directions = (declared.directions.iter())
            .map(|direction| {
                let changes: Vec<_> = direction.changes.iter().filter_map(find).collect();
                let mut modules: Vec<_> = (changes.iter())
                    .flat_map(|change| match change.module {
                        Some(module) => vec![module],
                        None => moved(change.control),
                    })
                    .collect();
                modules.sort_unstable();
                modules.dedup();
                Fires {
                    changes,
                    beats: direction.over_beats.filter(|beats| *beats > 0.0),
                    modules,
                }
            })
            .collect();
        Self {
            directions,
            fired: Cell::new(None),
            rng: declared.seed.map(Rng::new),
        }
    }

    /// The direction whose control is `control`, past the `own` controls of
    /// the piece's own.
    fn fires(&self, control: ControlIndex, own: usize) -> Option<&Fires> {
        (self.directions).get(usize::from(control.0).checked_sub(own)?)
    }
}

impl super::PieceControls {
    /// Takes a write of `value` to `control`, when it is a direction: `true`
    /// fires it, and it holds nothing.
    pub(super) fn press(&mut self, control: ControlIndex, value: RtValue) -> Option<RtValue> {
        self.firing.fires(control, self.settings.len())?;
        if value == RtValue::Bool(true) {
            self.firing.fired.set(Some(control));
        }
        Some(RtValue::Bool(false))
    }

    /// Whether `control` is a direction fired since this last said so.
    pub(crate) fn take_fired(&self, control: ControlIndex) -> bool {
        let fired = self.firing.fired.get() == Some(control);
        if fired {
            self.firing.fired.set(None);
        }
        fired
    }

    /// The change at `position` of those the direction `control` makes.
    pub(crate) fn change(&self, control: ControlIndex, position: usize) -> Option<Change> {
        let fires = self.firing.fires(control, self.settings.len())?;
        fires.changes.get(position).copied()
    }

    /// The module at `position` of those the direction `control` writes.
    pub(crate) fn changes_on(&self, control: ControlIndex, position: usize) -> Option<usize> {
        let fires = self.firing.fires(control, self.settings.len())?;
        fires.modules.get(position).copied()
    }

    /// The beats the direction `control` glides over, if it does.
    pub(crate) fn glides_over(&self, control: ControlIndex) -> Option<f64> {
        self.firing.fires(control, self.settings.len())?.beats
    }

    /// The module of the clock those beats are counted on, when the piece
    /// names one.
    pub(crate) fn main_clock(&self) -> Option<usize> {
        self.main_clock
    }

    /// The next random number, in `[0, 1)`. Allocation- and lock-free.
    pub(crate) fn draw(&mut self) -> f32 {
        self.firing.rng.as_mut().map_or(0.0, Rng::unit)
    }

    /// Draws on from where `previous`, which this takes over from, left off.
    pub(super) fn draw_on(&mut self, previous: &Self) {
        if let (Some(rng), Some(previous)) = (&mut self.firing.rng, &previous.firing.rng) {
            rng.clone_from(previous);
        }
    }
}

/// Whether `direction` is dropped while the piece is paused: one of its
/// changes is (it plays a note), read from `surfaces`.
pub(super) fn only_while_playing(direction: &Direction, surfaces: &SurfaceMap) -> bool {
    direction.changes.iter().any(|change| {
        let surface = surfaces.get(&change.module);
        let found = surface.and_then(|surface| surface.declaration(&change.control));
        found.is_some_and(|found| found.decl.only_while_playing)
    })
}

/// Where the random numbers of `directions` start, when they draw any:
/// under the render's seed, the same each time. Control thread.
pub(super) fn seed(directions: &[Direction]) -> Option<u64> {
    let mut changes = directions.iter().flat_map(|direction| &direction.changes);
    let draws = changes.any(|change| change.between.is_some());
    draws.then(|| within_module(PIECE, entropy))
}

/// The most settings `directions` can have gliding at once, a control of
/// the piece's own (among `own`) counting with each setting it moves.
pub(crate) fn most_glides(own: &[ShownControl], directions: &[Direction]) -> usize {
    let glides = |change: &DirectionChange| {
        let moves = (own.iter())
            .filter(|entry| change.module == PIECE && entry.control == change.control)
            .map(|entry| entry.moves.as_ref().map_or(0, Vec::len));
        1 + moves.sum::<usize>()
    };
    (directions.iter())
        .filter(|direction| direction.over_beats.is_some_and(|beats| beats > 0.0))
        .flat_map(|direction| &direction.changes)
        .map(glides)
        .sum()
}

#[cfg(test)]
#[path = "firing_tests.rs"]
mod tests;
