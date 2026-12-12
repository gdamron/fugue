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
//! once, as before. A cable that would not find room for both steps.

use super::super::releases::Previous;
use super::super::{CompiledRoute, SignalGraph};
use super::moved_to;
use super::order::reads_alongside;

impl SignalGraph {
    /// Crossfades each cable into input `port` of module `mi` that it had
    /// in `previous`, its connections before an install, and whose source
    /// the install rebuilt afresh: the cable falls from what it last
    /// carried, as heard, while the new instance's ramps in. Run after the
    /// port's lost cables glide out and before its new ones ramp in, while
    /// the onsets in flight still name their sources in the retired order.
    /// Allocation-free: it runs on the audio thread at each install.
    pub(in super::super) fn renew_routes(&mut self, mi: usize, port: usize, previous: Previous) {
        let Some(retired) = previous.modules else {
            return;
        };
        if !self.ramps_in_now(mi, port) {
            return;
        }
        let now = self.current_sample;
        let count = self.compiled_routes.get(mi).map_or(0, Vec::len);
        for r in 0..count {
            let new = self.compiled_routes[mi][r];
            if new.to_port != port || !previous.fresh.is(new.from_module) {
                continue;
            }
            let routes = &self.compiled_routes[mi][..r];
            let twin = |route: &&CompiledRoute| {
                route.to_port == port
                    && route.from_module == new.from_module
                    && route.from_port == new.from_port
            };
            // A cable made more than once is matched once for each time.
            let rank = routes.iter().filter(twin).count();
            let modules = &self.modules;
            let same = |old: &&CompiledRoute| {
                old.to_port == port
                    && old.from_port == new.from_port
                    && moved_to(retired, modules, old.from_module) == Some(new.from_module)
            };
            let Some(old) = previous.routes.iter().filter(same).nth(rank).copied() else {
                continue;
            };
            let alongside =
                reads_alongside(&self.process_groups, &self.group_of, new.from_module, mi);
            if old.delayed || !alongside || !self.onsets.has_room() || !self.releases.has_room() {
                continue;
            }
            // A cable still ramping in was heard only in part. The ramps
            // this install begins name their sources in its own order.
            let heard = self
                .onsets
                .take_retired(mi, port, (old.from_module, old.from_port), now);
            let carried = previous.carried(&old).filter(|value| value.is_finite());
            self.glide_out(mi, port, carried.unwrap_or(0.0) * heard);
            self.onsets
                .begin(mi, port, (new.from_module, new.from_port), now);
        }
    }
}
