//! A module's cables before an edit, matched to those it has after.
//!
//! A cable is its source module, that module's output port, and the input
//! port it goes into. One made more than once is matched once for each time
//! it was made: the first before with the first after, and so on. An
//! install changes the module order, so a source is found by its id.
//!
//! Matching runs on the audio thread as an edit installs: it neither
//! allocates, frees nor locks.

use indexmap::IndexMap;

use super::{CompiledRoute, CompiledTopology};
use crate::invention::runtime::ModuleInstance;

/// A module's connections before an edit.
#[derive(Clone, Copy)]
pub(crate) struct Previous<'a> {
    /// The input ports it had connected.
    pub(super) ports: &'a [usize],
    /// The routes into them.
    pub(super) routes: &'a [CompiledRoute],
    /// The whole topology then, which `routes` index, and the module's
    /// index in it.
    topology: &'a CompiledTopology,
    index: usize,
    /// The module map then, when an install put the modules in another
    /// order than the graph's now.
    pub(super) modules: Option<&'a IndexMap<String, ModuleInstance>>,
    /// Which modules the edit rebuilt afresh.
    pub(super) fresh: Fresh<'a>,
}

impl<'a> Previous<'a> {
    /// The connections of the module at `index` of `topology`, or `None`
    /// when it had no such module.
    pub(super) fn of(
        topology: &'a CompiledTopology,
        index: usize,
        modules: Option<&'a IndexMap<String, ModuleInstance>>,
        fresh: Fresh<'a>,
    ) -> Option<Self> {
        Some(Self {
            ports: topology.connected_in_ports.get(index)?,
            routes: topology.routes_into(index),
            topology,
            index,
            modules,
            fresh,
        })
    }

    /// Whether the module fed any cable before the edit. One that fed none
    /// was heard by nothing: what it hears can step in, and the cables the
    /// edit patches out of it ramp in instead.
    pub(super) fn fed_a_cable(&self) -> bool {
        (self.topology.compiled_routes.iter().flatten())
            .any(|route| route.from_module == self.index)
    }

    /// What each module's outputs last carried, as `routes` index them.
    pub(super) fn carry(&self) -> &'a [Vec<f32>] {
        &self.topology.out_prev
    }

    /// What the cable `route` last carried, if known.
    pub(super) fn carried(&self, route: &CompiledRoute) -> Option<f32> {
        self.carry()
            .get(route.from_module)?
            .get(route.from_port)
            .copied()
    }

    /// Where the source of `old` is in `modules`, the graph's own now, if
    /// it is still there.
    pub(super) fn source_now(
        &self,
        modules: &IndexMap<String, ModuleInstance>,
        old: &CompiledRoute,
    ) -> Option<usize> {
        match self.modules {
            None => Some(old.from_module),
            Some(then) => moved_to(then, modules, old.from_module),
        }
    }

    fn same(
        &self,
        modules: &IndexMap<String, ModuleInstance>,
        old: &CompiledRoute,
        new: &CompiledRoute,
    ) -> bool {
        (old.to_port, old.from_port) == (new.to_port, new.from_port)
            && self.source_now(modules, old) == Some(new.from_module)
    }

    /// The route that was cable `k` of `now`, the module's routes after the
    /// edit; `None` when the edit patched it in.
    pub(super) fn before(
        &self,
        modules: &IndexMap<String, ModuleInstance>,
        now: &[CompiledRoute],
        k: usize,
    ) -> Option<&'a CompiledRoute> {
        (self.routes.iter())
            .filter(|old| self.same(modules, old, &now[k]))
            .nth(twins_ahead(now, k))
    }

    /// Whether cable `k` of the module's routes before the edit is still
    /// one of `now`.
    pub(super) fn stays(
        &self,
        modules: &IndexMap<String, ModuleInstance>,
        now: &[CompiledRoute],
        k: usize,
    ) -> bool {
        (now.iter())
            .filter(|new| self.same(modules, &self.routes[k], new))
            .nth(twins_ahead(self.routes, k))
            .is_some()
    }

    /// Whether `now` has the cables into `port` the module had, in the same
    /// order, as most edits leave a port.
    pub(super) fn unchanged(
        &self,
        modules: &IndexMap<String, ModuleInstance>,
        now: &[CompiledRoute],
        port: usize,
    ) -> bool {
        let into = |route: &&CompiledRoute| route.to_port == port;
        let mut now = now.iter().filter(into);
        let kept = |old| now.next().is_some_and(|new| self.same(modules, old, new));
        self.routes.iter().filter(into).all(kept) && now.next().is_none()
    }
}

/// How many routes ahead of `k` in `routes` are the same cable made again.
fn twins_ahead(routes: &[CompiledRoute], k: usize) -> usize {
    let cable = |route: &CompiledRoute| (route.from_module, route.from_port, route.to_port);
    (routes[..k].iter())
        .filter(|route| cable(route) == cable(&routes[k]))
        .count()
}

/// The index, in `modules`, of the module at `index` of `retired`.
pub(super) fn moved_to(
    retired: &IndexMap<String, ModuleInstance>,
    modules: &IndexMap<String, ModuleInstance>,
    index: usize,
) -> Option<usize> {
    let (id, _) = retired.get_index(index)?;
    modules.get_index_of(id)
}

/// Which modules of an installed map, by index, an install built afresh:
/// neither moved in from the running map nor taking over the instance
/// they replace (see [`crate::Module::take_over`]). A cable out of one
/// keeps its source's id but not what it plays. Outside an install, none.
#[derive(Clone, Copy, Default)]
pub(crate) struct Fresh<'a> {
    survivor: &'a [bool],
    inherited: &'a [bool],
}

impl<'a> Fresh<'a> {
    /// The modules neither `survivor` nor `inherited` marks.
    pub(super) fn of(survivor: &'a [bool], inherited: &'a [bool]) -> Self {
        Self {
            survivor,
            inherited,
        }
    }

    /// Whether the module at `index` was built afresh.
    pub(super) fn is(&self, index: usize) -> bool {
        self.survivor.get(index) == Some(&false) && self.inherited.get(index) == Some(&false)
    }
}
