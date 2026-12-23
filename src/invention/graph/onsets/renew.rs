//! Cables out of a module an edit rebuilt, which come in as new cables.
//!
//! A module rebuilt afresh keeps its id, so each of its cables is the same
//! cable before and after the edit, and what the new instance plays would
//! step in where the old one left off: a click. So, on an input that fades
//! in, each such cable counts as one lost and one patched in, as a swap
//! made by disconnecting and connecting does: what the old instance last
//! carried glides out (see [`super::super::releases`]) beneath the new one
//! ramping in from silence, over the same length. A module that took over
//! the running instance (see [`crate::Module::take_over`]) carries on and is
//! left alone, and an input that does not fade in takes the new instance at
//! once, as does a cable that would not find room for both.

use super::super::cables::Previous;
use super::super::SignalGraph;
use super::order::reads_alongside;
use super::{Onsets, MAX_ONSETS};

impl SignalGraph {
    /// Whether a cable patched into input `port` of module `mi` now ramps
    /// in: the port fades in, something has been heard to step from, and
    /// its module is not still to play a departure from it, which carries
    /// on instead.
    pub(super) fn ramps_in_now(&self, mi: usize, port: usize) -> bool {
        let now = self.current_sample;
        self.fades_in(mi, port) && now > 0 && !self.onsets.departed(mi, port, now)
    }

    /// Crossfades each cable into input `port` of module `mi` that it had
    /// in `previous`, its connections before an install, and whose source
    /// the install rebuilt afresh: the cable falls from what it last
    /// carried, as heard, while the new instance's ramps in. Run after the
    /// port's lost cables glide out and before its new ones ramp in, while
    /// the onsets in flight still name their sources in the retired order.
    /// Allocation-free: it runs on the audio thread at each install.
    pub(in super::super) fn renew_routes(&mut self, mi: usize, port: usize, previous: Previous) {
        // Only an install rebuilds a module.
        if previous.modules.is_none() || !self.ramps_in_now(mi, port) {
            return;
        }
        let now = self.current_sample;
        for k in 0..self.topology.routes_into(mi).len() {
            let routes = self.topology.routes_into(mi);
            let new = routes[k];
            if new.to_port != port || !previous.fresh.is(new.from_module) {
                continue;
            }
            let Some(old) = previous.before(&self.modules, routes, k) else {
                continue;
            };
            let alongside = reads_alongside(
                &self.topology.process_groups,
                &self.topology.group_of,
                new.from_module,
                mi,
            );
            if old.delayed || !alongside || !self.onsets.has_room() || !self.releases.has_room() {
                continue;
            }
            // A cable still ramping in was heard only in part. The ramps
            // this install begins name their sources in its own order.
            let heard = self
                .onsets
                .take_retired(mi, port, (old.from_module, old.from_port), now);
            let carried = previous.carried(old).filter(|value| value.is_finite());
            self.glide_out(mi, port, carried.unwrap_or(0.0) * heard);
            self.onsets
                .begin(mi, port, (new.from_module, new.from_port), now);
        }
    }
}

impl Onsets {
    /// Whether another onset would find a slot.
    fn has_room(&self) -> bool {
        self.len < MAX_ONSETS
    }

    /// [`Self::take`], of a cable that ramped in before the install now
    /// running, whose source still indexes the retired order.
    fn take_retired(
        &mut self,
        module: usize,
        port: usize,
        source: (usize, usize),
        now: u64,
    ) -> f32 {
        self.take_if(module, port, source, now, |onset| !onset.current)
    }
}
