//! What a warm-up replays (see `super`): the inner modules that settle,
//! and every module they depend on, listed in process order so a warm-up
//! runs those alone.

use crate::invention::development::compiled_graph::{CompiledDevelopmentGraph, Source};

/// Sized as the instance is built; marked and listed on the audio thread,
/// allocation-free.
pub(in crate::invention::development) struct Replay {
    /// Per inner module: whether the warm-up replays it.
    marked: Box<[bool]>,
    /// The modules marked, in process order, in the first `len` places.
    order: Box<[usize]>,
    len: usize,
}

impl Replay {
    /// Control thread: allocates.
    pub(super) fn new(modules: usize) -> Self {
        Self {
            marked: vec![false; modules].into_boxed_slice(),
            order: vec![0; modules].into_boxed_slice(),
            len: 0,
        }
    }

    /// Marks module `m` as settling, or not, before [`Self::list`].
    pub(super) fn settles(&mut self, m: usize, settles: bool) {
        self.marked[m] = settles;
    }

    pub(super) fn marks(&self, m: usize) -> bool {
        self.marked[m]
    }

    /// Marks, from what settles back along its routes, every module the
    /// warm-up replays, and lists them in process order. What it does not
    /// replay is either still, so its state is the same however long it
    /// was not processed, or exact, moved on by `advance`.
    pub(super) fn list(&mut self, graph: &CompiledDevelopmentGraph) {
        for &group in graph.group_order.iter().rev() {
            for &m in graph.groups[group].members.iter().rev() {
                if !self.marked[m] {
                    continue;
                }
                for route in &graph.routes[m] {
                    if let Source::Module { module, .. } = route.source {
                        self.marked[module] = true;
                    }
                }
            }
        }
        self.len = 0;
        for &group in &graph.group_order {
            for &m in &graph.groups[group].members {
                if self.marked[m] {
                    self.order[self.len] = m;
                    self.len += 1;
                }
            }
        }
    }

    /// The modules the warm-up replays, in process order.
    pub(in crate::invention::development) fn order(&self) -> &[usize] {
        &self.order[..self.len]
    }
}
