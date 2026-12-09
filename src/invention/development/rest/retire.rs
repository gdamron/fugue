//! Retiring: the tail of a module that rings down (see
//! [`crate::traits::rest::Tail`]), once nobody can hear it, is cleared so
//! the instance holding it can rest.
//!
//! After a block that did not put it to rest, an instance holding a module
//! that rings down asks each such module for its tail. It retires them
//! once, for at least the longest hold any of them asks:
//!
//! - nothing has fed any of them;
//! - each has stayed under the threshold of its own peak since it last
//!   woke, what it plays and what it holds;
//! - the instance's outputs have stayed under the threshold of the
//!   loudest tail's peak;
//!
//! and once every tail can be cleared and the instance would then rest by
//! the rule (every other module in it would rest). It clears them
//! ([`Module::retire`](crate::Module::retire)) as the next block starts,
//! unless a write reached it meanwhile or a tail can no longer be cleared;
//! that block plays the silence they now hold, and the instance rests by
//! the rule as it does after any silence. Retiring never rests an instance
//! itself. Deciding and clearing fall in different blocks, so neither
//! block does the work of both: the block that clears renders voices that
//! are already asleep.
//!
//! How far under its peak a tail must fall is the render's choice
//! ([`RetiringScope`]): 80 dB unless a test or bench says otherwise,
//! never a document. Allocation-, lock- and free-free on the audio thread.

use std::cell::Cell;

use super::super::compiled_graph::{CompiledDevelopmentGraph, ExternalOutputRoute};
use super::{warming, Resting};
use crate::traits::rest::Cleared;
use crate::MAX_BLOCK;

/// How far under its own peak a tail falls before it retires, when
/// nothing says otherwise, in decibels.
pub(crate) const DEFAULT_THRESHOLD_DB: f32 = 80.0;

/// [`DEFAULT_THRESHOLD_DB`] as a fraction of the peak.
const DEFAULT_THRESHOLD: f32 = 1.0e-4;

thread_local! {
    static RETIRING: Cell<Option<f32>> = const { Cell::new(Some(DEFAULT_THRESHOLD)) };
}

/// The fraction of its peak a tail `decibels` under it is at. Control
/// thread.
pub(crate) fn threshold(decibels: f32) -> f32 {
    if decibels == DEFAULT_THRESHOLD_DB {
        return DEFAULT_THRESHOLD;
    }
    10f32.powf(-decibels / 20.0)
}

/// Sets whether instances retire tails for the renders on this thread,
/// and how far under its peak a tail must fall (as a fraction of it),
/// until dropped; scopes nest. Never allocates.
#[must_use = "the scope ends when this value is dropped"]
pub(crate) struct RetiringScope {
    outer: Option<f32>,
}

impl RetiringScope {
    /// `None` turns retiring off.
    pub(crate) fn enter(threshold: Option<f32>) -> Self {
        Self {
            outer: RETIRING.with(|retiring| retiring.replace(threshold)),
        }
    }
}

impl Drop for RetiringScope {
    fn drop(&mut self) {
        RETIRING.with(|retiring| retiring.set(self.outer));
    }
}

/// The threshold tails retire at on this thread now, as a fraction of
/// their peak; `None` while retiring is off.
#[inline]
fn retiring() -> Option<f32> {
    RETIRING.with(Cell::get)
}

/// What an instance knows of the tails its modules hold.
pub(super) struct Tails {
    /// The inner modules that ring down, in process order.
    ringing: Box<[usize]>,
    /// Per inner module: how it answers once cleared, for the tails that
    /// can be cleared now.
    cleared: Box<[Option<Cleared>]>,
    /// Frames every tail and the outputs have stayed quiet for.
    quiet: u64,
    /// Whether its tails retire as the next block starts.
    due: bool,
    /// Tails retired since it was built.
    retired: u64,
}

impl Tails {
    /// Control thread: allocates.
    pub(super) fn new(graph: &CompiledDevelopmentGraph) -> Self {
        let ringing = (graph.modules.iter().enumerate())
            .filter(|(_, m)| m.module().rings_down())
            .map(|(i, _)| i)
            .collect();
        Self {
            ringing,
            cleared: vec![None; graph.modules.len()].into_boxed_slice(),
            quiet: 0,
            due: false,
            retired: 0,
        }
    }

    /// How inner module `m` answers once cleared, while a retire is being
    /// weighed and its tail can be cleared.
    pub(super) fn cleared(&self, m: usize) -> Option<Cleared> {
        self.cleared[m]
    }

    /// Tails retired since it was built.
    pub(super) fn retired(&self) -> u64 {
        self.retired
    }

    /// The instance woke: what it holds is struck afresh.
    pub(super) fn woke(&mut self) {
        self.quiet = 0;
        self.due = false;
    }

    /// After a processed block: counts how long every tail and the
    /// outputs have stayed quiet, and whether every tail has held for long
    /// enough and can be cleared. Marks how each answers once cleared.
    fn ripe(
        &mut self,
        graph: &CompiledDevelopmentGraph,
        outputs: &[[f32; MAX_BLOCK]],
        frames: usize,
        threshold: f32,
    ) -> bool {
        let (mut any, mut quiet, mut clearable) = (false, true, true);
        let (mut hold, mut peak) = (0u64, 0.0f32);
        for &m in self.ringing.iter() {
            let tail = graph.modules[m].module().tail();
            self.cleared[m] = tail.and_then(|tail| tail.cleared);
            let Some(tail) = tail else {
                continue;
            };
            any = true;
            hold = hold.max(tail.hold);
            peak = peak.max(tail.peak);
            // Not a number never counts as quiet.
            quiet &= !tail.fed && tail.level <= threshold;
            clearable &= tail.cleared.is_some();
        }
        if !any {
            self.quiet = 0;
            return false;
        }
        let floor = peak * threshold;
        quiet &= (outputs.iter()).all(|block| block[..frames].iter().all(|x| x.abs() <= floor));
        if !quiet {
            self.quiet = 0;
            return false;
        }
        self.quiet = self.quiet.saturating_add(frames as u64);
        self.quiet >= hold && clearable
    }

    /// Clears every tail, when every tail it holds can still be cleared.
    fn retire(&mut self, graph: &mut CompiledDevelopmentGraph) {
        let clearable = (self.ringing.iter())
            .filter_map(|&m| graph.modules[m].module().tail())
            .all(|tail| tail.cleared.is_some());
        if !clearable {
            return;
        }
        for &m in self.ringing.iter() {
            let module = graph.modules[m].module_mut();
            if module.tail().is_some() {
                module.retire();
            }
        }
        self.retired += 1;
    }

    /// Forgets how the tails would answer once cleared.
    fn forget(&mut self) {
        for &m in self.ringing.iter() {
            self.cleared[m] = None;
        }
    }
}

impl Resting {
    /// A block played with resting off: a retire decided before it is
    /// called off, and every tail is weighed afresh.
    pub(in crate::invention::development) fn retiring_paused(&mut self) {
        self.tails.due = false;
        self.tails.quiet = 0;
    }

    /// As a block starts, before it is processed: clears the tails the last
    /// block found nobody can hear, unless a write reached the instance
    /// since or one waits to land in it.
    pub(in crate::invention::development) fn retire_due(
        &mut self,
        graph: &mut CompiledDevelopmentGraph,
    ) {
        if !std::mem::take(&mut self.tails.due) {
            return;
        }
        self.tails.quiet = 0;
        if !self.dirty && !warming() && retiring().is_some() && !automation_waiting(graph) {
            self.tails.retire(graph);
        }
    }

    /// After a processed block that did not put it to rest: finds whether
    /// the tails its modules hold are past anyone hearing, and the instance
    /// would then rest by the rule, so that they retire as the next block
    /// starts.
    pub(in crate::invention::development) fn consider_tails(
        &mut self,
        graph: &CompiledDevelopmentGraph,
        inputs: &[[f32; MAX_BLOCK]],
        outputs: &[[f32; MAX_BLOCK]],
        routes: &[ExternalOutputRoute],
        frames: usize,
    ) {
        if self.never || self.tails.ringing.is_empty() || frames == 0 || warming() {
            return;
        }
        let Some(threshold) = retiring() else {
            self.tails.quiet = 0;
            return;
        };
        if !self.tails.ripe(graph, outputs, frames, threshold) {
            return;
        }
        let rests = !automation_waiting(graph)
            && self.classify(graph, inputs, frames, true).is_some()
            && self.routes_silent(routes);
        self.tails.due = rests;
        self.tails.forget();
    }
}

/// Whether a write waits to land in a module of `graph`.
fn automation_waiting(graph: &CompiledDevelopmentGraph) -> bool {
    (graph.modules.iter()).any(|m| m.module().automation_waiting())
}
