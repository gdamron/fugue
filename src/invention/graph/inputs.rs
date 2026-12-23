//! Bringing a module's inputs in line with the cables an edit leaves it.
//!
//! What a port does depends on whether a cable fed it before the edit and
//! whether one does now:
//!
//! | Before | Now | The port |
//! | --- | --- | --- |
//! | yes | yes | is [recabled](SignalGraph::recable_input): its routes' throughout, each cable lost gliding out and each gained ramping in |
//! | no | yes | is [patched](SignalGraph::patch_input): its cables ramp in |
//! | yes | no | is [unpatched](SignalGraph::unpatch_input): it glides to rest |
//! | no | no | is left as it is, keeping a value written to it (see [`crate::Module::set_input`]) or the glide it is in |
//!
//! Which ports ramp cables in and which take them at once is in
//! [`super::onsets`]; what glides out, and to where, in [`super::releases`].
//! It all runs on the audio thread at each install, allocation-free, and
//! costs nothing for the modules an edit leaves alone.

use super::cables::Previous;
use super::SignalGraph;

impl SignalGraph {
    /// Brings module `mi`'s inputs in line with the graph's connectivity.
    /// `was` is its connections before, for the same instance; `None` treats
    /// the module as starting fresh, with no ramp or glide in flight: each
    /// port connected takes its cables at once, and every other is cleared.
    pub(super) fn reset_module_inputs(&mut self, mi: usize, was: Option<Previous>) {
        let ports = self
            .modules
            .get_index(mi)
            .map_or(0, |(_, inst)| inst.module().inputs().len());
        for port in 0..ports {
            let now = (self.topology.connected_in_ports.get(mi))
                .is_some_and(|connected| connected.contains(&port));
            let Some(was) = was else {
                self.declare_input(mi, port, now);
                continue;
            };
            match (was.ports.contains(&port), now) {
                (true, true) => self.recable_input(mi, port, was),
                (false, true) => self.patch_input(mi, port, was),
                (true, false) => self.unpatch_input(mi, port, was),
                (false, false) => {}
            }
        }
    }

    /// Glides out each cable `port` lost, crossfades each whose source was
    /// rebuilt, then ramps in each it gained: an order the ramps rely on, as
    /// those in flight still name their sources as before the edit.
    fn recable_input(&mut self, mi: usize, port: usize, was: Previous) {
        self.release_routes(mi, port, was);
        self.renew_routes(mi, port, was);
        self.ramp_in(mi, port, was);
        self.declare_input(mi, port, true);
    }

    /// Ramps the cables patched into `port` in, unless nothing heard the
    /// module before (it is no sink and fed no cable): they then play at
    /// once. Where the port was as it still released glides out beneath
    /// them, on a port that fades in, unless a cable steps in.
    fn patch_input(&mut self, mi: usize, port: usize, was: Previous) {
        let held = self.releases.cancel_all(mi, port, self.current_sample);
        self.declare_input(mi, port, true);
        let heard = self.topology.sink_indices.contains(&mi) || was.fed_a_cable();
        let stepped = heard && self.ramp_in(mi, port, was);
        if held != 0.0 && !stepped && self.fades_in(mi, port) {
            self.glide_out(mi, port, held);
        }
    }

    /// Glides `port` to rest from all it last heard, still declared
    /// connected, or lets it go at once where it cannot glide.
    fn unpatch_input(&mut self, mi: usize, port: usize, was: Previous) {
        let shares = self.releases.cancel_all(mi, port, self.current_sample);
        if !self.release_input(mi, port, was, shares) {
            self.declare_input(mi, port, false);
        }
    }

    /// Declares `port` connected, for routing to fill each block, or clears
    /// it and declares it unconnected. Clears the whole buffer, not just the
    /// active span, so it never holds routed samples that a larger block
    /// size would later expose.
    fn declare_input(&mut self, mi: usize, port: usize, connected: bool) {
        let Some((_, inst)) = self.modules.get_index_mut(mi) else {
            return;
        };
        let module = inst.module_mut();
        if !connected {
            module.input_block_mut(port).fill(0.0);
        }
        module.set_input_connected(port, connected);
    }
}
