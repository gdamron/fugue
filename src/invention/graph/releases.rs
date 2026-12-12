//! Unpatched inputs that glide to rest instead of stepping there.
//!
//! An edit that unpatches an input would step what its module hears, from
//! the value the connection last carried to the one an unconnected input
//! holds: a click on audio, a jump on a modulated parameter. So the graph
//! holds such an input where the connection left it, still declared
//! connected, and glides it over [`RELEASE_SECONDS`] to where its module
//! says it rests (see [`crate::Module::input_rest`]), then lets it go as
//! before: cleared and declared unconnected. A port patched again before
//! then is the connection's once more, or, on a port whose cables ramp in
//! (see [`super::onsets`]), glides out from where it was beneath them.
//!
//! An input summed from several cables that loses only some of them would
//! step the same way, from the old sum to the new one. So each cable it
//! loses leaves a *share*: what that cable last carried, added to what the
//! remaining routes carry and gliding to 0 over the same length. The input
//! stays the routes' throughout and glides from the old sum to the new.
//!
//! Releases live in a fixed set of slots, so starting, playing and ending
//! one never allocates; a release past them lets its input go at once.

use indexmap::IndexMap;

use super::{CompiledRoute, SignalGraph};
use crate::invention::runtime::ModuleInstance;

/// How long an unpatched input takes to come to rest.
pub(crate) const RELEASE_SECONDS: f32 = 0.01;

/// The most inputs releasing at once.
const MAX_RELEASES: usize = 64;

/// The release length before a sample rate is known: 10 ms at 48 kHz.
const DEFAULT_FRAMES: u64 = 480;

/// One unpatched input on its way to rest, or one cable's share of an
/// input that keeps others.
#[derive(Clone, Copy, Default)]
struct Release {
    module: usize,
    port: usize,
    from: f32,
    to: f32,
    /// The sample the release started at.
    start: u64,
    /// A removed cable's share, added to the input's remaining routes and
    /// gliding to 0, rather than the whole input.
    share: bool,
    /// A share's cable: its source module, in the graph's order, and port
    /// (`NO_SOURCE` once that module is gone).
    source: (usize, usize),
}

/// The source of a share whose module is gone.
const NO_SOURCE: (usize, usize) = (usize::MAX, usize::MAX);

impl Release {
    /// The input's value at `sample` of a release `frames` long: one step of
    /// the glide already taken at its first sample, `to` from its last on.
    #[inline]
    fn value(&self, sample: u64, frames: u64) -> f32 {
        let taken = (sample.saturating_sub(self.start) + 1).min(frames);
        self.from + (self.to - self.from) * (taken as f32 / frames as f32)
    }

    /// What the input last heard of the release by sample `now`: where it
    /// starts, if it has not played yet.
    #[inline]
    fn heard(&self, now: u64, frames: u64) -> f32 {
        if now > self.start {
            self.value(now - 1, frames)
        } else {
            self.from
        }
    }
}

/// The inputs releasing in a graph.
pub(crate) struct Releases {
    slots: [Release; MAX_RELEASES],
    len: usize,
    frames: u64,
}

impl Default for Releases {
    fn default() -> Self {
        Self {
            slots: [Release::default(); MAX_RELEASES],
            len: 0,
            frames: DEFAULT_FRAMES,
        }
    }
}

impl Releases {
    /// Times releases for `sample_rate`.
    fn set_sample_rate(&mut self, sample_rate: u32) {
        self.frames = ((sample_rate as f32 * RELEASE_SECONDS) as u64).max(1);
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether another release would find a slot.
    pub(super) fn has_room(&self) -> bool {
        self.len < MAX_RELEASES
    }

    /// Starts `release`, or reports there is no room.
    fn begin(&mut self, release: Release) -> bool {
        if self.len == MAX_RELEASES || !release.from.is_finite() || !release.to.is_finite() {
            return false;
        }
        self.slots[self.len] = release;
        self.len += 1;
        true
    }

    /// Forgets the release of the whole of `port` of `module`, reporting
    /// whether there was one. The shares of cables it lost stay.
    pub(super) fn cancel(&mut self, module: usize, port: usize) -> bool {
        let found = (0..self.len).find(|&i| {
            let release = self.slots[i];
            release.module == module && release.port == port && !release.share
        });
        found.inspect(|&i| self.swap_remove(i)).is_some()
    }

    /// Forgets every release of `port` of `module`, returning what its
    /// input last heard of them by sample `now`.
    pub(super) fn cancel_all(&mut self, module: usize, port: usize, now: u64) -> f32 {
        let mut heard = 0.0;
        let mut i = 0;
        while i < self.len {
            let release = self.slots[i];
            if release.module == module && release.port == port {
                heard += release.heard(now, self.frames);
                self.swap_remove(i);
            } else {
                i += 1;
            }
        }
        heard
    }

    /// Moves every release to its module's index in a new module order,
    /// dropping those of modules `new_of` does not carry over, and each
    /// share's source to where `source_of` puts it.
    pub(super) fn remap(
        &mut self,
        new_of: impl Fn(usize) -> Option<usize>,
        source_of: impl Fn(usize) -> Option<usize>,
    ) {
        let mut i = 0;
        while i < self.len {
            match new_of(self.slots[i].module) {
                Some(new) => {
                    let release = &mut self.slots[i];
                    release.module = new;
                    let (from, port) = release.source;
                    let from = (from != usize::MAX).then(|| source_of(from)).flatten();
                    release.source = from.map_or(NO_SOURCE, |from| (from, port));
                    i += 1;
                }
                None => self.swap_remove(i),
            }
        }
    }

    /// Forgets one share of `port` of `module` whose cable comes from
    /// `source`, reporting whether there was one.
    fn cancel_share(&mut self, module: usize, port: usize, source: (usize, usize)) -> bool {
        let found = (0..self.len).find(|&i| {
            let release = self.slots[i];
            release.share
                && release.module == module
                && release.port == port
                && release.source == source
        });
        found.inspect(|&i| self.swap_remove(i)).is_some()
    }

    /// Forgets every release.
    pub(super) fn clear(&mut self) {
        self.len = 0;
    }

    fn swap_remove(&mut self, i: usize) {
        self.len -= 1;
        self.slots[i] = self.slots[self.len];
    }
}

/// A module's connections before an edit: the ports it had connected, the
/// routes into them, every module's last outputs as of then (indexed as
/// those routes are), every module's routes as of then with the module's
/// index among them, and, when those routes index another module order
/// than the graph's now, that order's module map, to match sources by id,
/// and which modules the edit rebuilt fresh.
#[derive(Clone, Copy)]
pub(crate) struct Previous<'a> {
    pub(super) ports: &'a [usize],
    pub(super) routes: &'a [CompiledRoute],
    pub(super) carry: &'a [Vec<f32>],
    pub(super) everyone: &'a [Vec<CompiledRoute>],
    pub(super) index: usize,
    pub(super) modules: Option<&'a IndexMap<String, ModuleInstance>>,
    pub(super) fresh: Fresh<'a>,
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

impl Previous<'_> {
    /// Whether the module fed any cable before the edit. One that fed none
    /// was heard by nothing: what it hears can step in, and the cables the
    /// edit patches out of it ramp in instead.
    pub(super) fn fed_a_cable(&self) -> bool {
        self.everyone
            .iter()
            .flatten()
            .any(|route| route.from_module == self.index)
    }

    /// What the cable `route` last carried, if known.
    pub(super) fn carried(&self, route: &CompiledRoute) -> Option<f32> {
        self.carry
            .get(route.from_module)?
            .get(route.from_port)
            .copied()
    }
}

impl SignalGraph {
    /// Times the graph's input releases and its pause fade for
    /// `sample_rate`.
    pub(crate) fn set_sample_rate(&mut self, sample_rate: u32) {
        self.releases.set_sample_rate(sample_rate);
        self.onsets.set_sample_rate(sample_rate);
        self.pause.set_sample_rate(sample_rate);
    }

    /// Starts releasing input `port` of module `mi`, just unpatched, from
    /// where `previous` left it plus `shares`, what it last heard of the
    /// cables it lost before; or reports that it lets go at once (its
    /// module says so, the value is unknown, or there is no room).
    pub(super) fn release_input(
        &mut self,
        mi: usize,
        port: usize,
        previous: Previous,
        shares: f32,
    ) -> bool {
        let Some((_, inst)) = self.modules.get_index(mi) else {
            return false;
        };
        let Some(to) = inst.module().input_rest(port) else {
            // Its module plays the departure, and carries on if the port is
            // patched again before it plays.
            let now = self.current_sample;
            self.onsets.cancel_port(mi, port, previous.carry, now);
            self.onsets.depart(mi, port, now);
            return false;
        };
        // What the routes into `port` last summed to, as heard: a cable
        // still ramping in was heard only in part.
        let mut held = Some(0.0);
        for route in previous.routes.iter().filter(|route| route.to_port == port) {
            let source = (route.from_module, route.from_port);
            let heard = self.onsets.take(mi, port, source, self.current_sample);
            held = held
                .zip(previous.carried(route))
                .map(|(sum, carried)| sum + carried * heard);
        }
        let falling = self
            .onsets
            .cancel_port(mi, port, previous.carry, self.current_sample);
        let Some(from) = held else {
            return false;
        };
        self.releases.begin(Release {
            module: mi,
            port,
            from: from + shares + falling,
            to,
            start: self.current_sample,
            share: false,
            source: NO_SOURCE,
        })
    }

    /// Glides out `from`, what input `port` of module `mi` was last heard
    /// at as it released, beneath the cables patched in again, which ramp
    /// in (see [`super::onsets`]): a share whose cable is gone. Steps to
    /// the cables, as before, when there is no room.
    pub(super) fn glide_out(&mut self, mi: usize, port: usize, from: f32) {
        if from == 0.0 {
            return;
        }
        self.releases.begin(Release {
            module: mi,
            port,
            from,
            to: 0.0,
            start: self.current_sample,
            share: true,
            source: NO_SOURCE,
        });
    }

    /// Glides out each cable input `port` of module `mi` had in `previous`
    /// and has no longer, the port still connected: a share of what the
    /// cable last carried, gliding to 0 on top of the routes that remain.
    /// A cable patched in again as its share glides is the routes' at once,
    /// as a port patched again as it releases is. An edit that also patches
    /// in a new cable glides none out. A cable is its source
    /// module (by id, or by index when `previous` is in the graph's own
    /// order) and port, and one made twice counts twice. A share
    /// past the slots, or of a cable whose value is unknown, steps as
    /// before.
    ///
    /// On a port that fades in (see [`crate::Module::input_fades_in`]) each
    /// new cable ramps in instead (see [`super::onsets`]), a cable patched
    /// in again included, so the cables it lost glide out beneath them: a
    /// crossfade.
    pub(super) fn release_routes(&mut self, mi: usize, port: usize, previous: Previous) {
        let fades = self.fades_in(mi, port);
        let now: &[CompiledRoute] = self.compiled_routes.get(mi).map_or(&[], Vec::as_slice);
        let into = |route: &&CompiledRoute| route.to_port == port;
        // Where each route's source is now, if it still runs.
        let source_now = |old: &CompiledRoute| match previous.modules {
            None => Some(old.from_module),
            Some(modules) => {
                id_at(modules, old.from_module).and_then(|id| self.modules.get_index_of(id))
            }
        };
        let same = |old: &CompiledRoute, new: &CompiledRoute| {
            old.from_port == new.from_port && source_now(old) == Some(new.from_module)
        };
        // The same cable among routes of one generation.
        let twin = |a: &CompiledRoute, b: &&CompiledRoute| {
            a.from_module == b.from_module && a.from_port == b.from_port
        };
        let (then, now) = (previous.routes.iter().filter(into), now.iter().filter(into));
        // The same cables in the same order, as most edits leave a port:
        // none lost, none patched in again.
        let mut pairs = then.clone().zip(now.clone());
        if then.clone().count() == now.clone().count() && pairs.all(|(old, new)| same(old, new)) {
            return;
        }
        // A cable patched in again cuts its share short. Any other cable
        // patched in makes the edit a reroute, such as a module inserted
        // into the chain, which steps to the new routes as before: gliding
        // the old cables out on top of their replacements would double them.
        let mut rerouted = false;
        for (k, new) in now.clone().enumerate() {
            let rank = now.clone().take(k).filter(|r| twin(new, r)).count();
            if rank >= then.clone().filter(|old| same(old, new)).count() && !fades {
                let source = (new.from_module, new.from_port);
                rerouted |= !self.releases.cancel_share(mi, port, source);
            }
        }
        if rerouted {
            return;
        }
        for (k, old) in then.clone().enumerate() {
            let rank = then.clone().take(k).filter(|r| twin(old, r)).count();
            if rank < now.clone().filter(|new| same(old, new)).count() {
                continue;
            }
            // A cable still ramping in was heard only in part.
            let source = (old.from_module, old.from_port);
            let heard = self.onsets.take(mi, port, source, self.current_sample);
            // On a port that fades in, it falls with its source playing,
            // unless its source was rebuilt: what plays there is new.
            let still =
                source_now(old).filter(|&from| fades && !old.delayed && !previous.fresh.is(from));
            let now = self.current_sample;
            let falls = still.is_some_and(|from| {
                let source = (from, old.from_port);
                self.onsets.ramp_out(
                    (&self.process_groups, &self.group_of),
                    (mi, port),
                    source,
                    heard,
                    now,
                )
            });
            if falls {
                continue;
            }
            let carried = previous.carried(old).map(|carried| carried * heard);
            let Some(from) = carried.filter(|&from| from != 0.0) else {
                continue;
            };
            self.releases.begin(Release {
                module: mi,
                port,
                from,
                to: 0.0,
                start: self.current_sample,
                share: true,
                source: source_now(old).map_or(NO_SOURCE, |m| (m, old.from_port)),
            });
        }
    }

    /// Writes frames `from..from + frames` of the segment into the inputs
    /// of module `module` that are releasing, at its frame 0, gliding each
    /// to where its module says it rests as of this span.
    pub(super) fn play_releases(&mut self, module: usize, from: usize, frames: usize) {
        let first = self.segment.start + from as u64;
        let length = self.releases.frames;
        for i in 0..self.releases.len {
            let release = self.releases.slots[i];
            if release.module != module {
                continue;
            }
            if release.share {
                if let Some((_, inst)) = self.modules.get_index_mut(module) {
                    let input = inst.module_mut().input_block_mut(release.port);
                    for (k, x) in input[..frames].iter_mut().enumerate() {
                        *x += release.value(first + k as u64, length);
                    }
                }
                continue;
            }
            if let Some((_, inst)) = self.modules.get_index_mut(module) {
                // A control written since the release began (as a reload's
                // are, after its edit) moves where it rests: it glides on
                // from where it is to there, a release's length from now.
                let rest = inst.module().input_rest(release.port);
                let rest = rest.filter(|to| to.is_finite()).unwrap_or(release.to);
                let release = if rest == release.to {
                    release
                } else {
                    let now = first.max(release.start);
                    let at = release.value(now.saturating_sub(1), length);
                    let from = if now == release.start {
                        release.from
                    } else {
                        at
                    };
                    let moved = Release {
                        from,
                        to: rest,
                        start: now,
                        ..release
                    };
                    self.releases.slots[i] = moved;
                    moved
                };
                let input = inst.module_mut().input_block_mut(release.port);
                for (k, x) in input[..frames].iter_mut().enumerate() {
                    *x = release.value(first + k as u64, length);
                }
            }
        }
    }

    /// Lets go of each input whose release has played out by the end of the
    /// block: cleared and declared unconnected, as an unpatched input is. A
    /// share that has played out just ends.
    pub(super) fn finish_releases(&mut self) {
        let mut i = 0;
        while i < self.releases.len {
            let release = self.releases.slots[i];
            if self.current_sample < release.start + self.releases.frames {
                i += 1;
                continue;
            }
            if release.share {
                self.releases.swap_remove(i);
                continue;
            }
            if let Some((_, inst)) = self.modules.get_index_mut(release.module) {
                let module = inst.module_mut();
                module.input_block_mut(release.port).fill(0.0);
                module.set_input_connected(release.port, false);
            }
            self.releases.swap_remove(i);
        }
    }
}

/// The id of the module at `index` of `modules`.
pub(super) fn id_at(modules: &IndexMap<String, ModuleInstance>, index: usize) -> Option<&str> {
    modules.get_index(index).map(|(id, _)| id.as_str())
}

#[cfg(test)]
mod tests;
