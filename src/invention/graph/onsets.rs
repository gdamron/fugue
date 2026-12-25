//! Cables patched into an audio input that ramp in instead of stepping in.
//!
//! An edit that patches a sounding source into an audio input would step
//! what its module hears, from what the input carried to that plus the new
//! cable's signal: a click. So the graph ramps each such cable in, alone,
//! from silence over ten milliseconds: the input hears the routes it
//! had, and the new cable scaled by a gain rising linearly from 0 to 1. A
//! cable the same edit unpatches from such a port falls the same way, its
//! source still playing, so a swap or a module inserted into a chain
//! crossfades. A falling cable whose source is gone, or no longer runs
//! ahead of the input's module, glides out from what it last carried
//! instead (see [`super::releases`]). Only inputs whose module says they
//! fade in do (see [`crate::Module::input_fades_in`]): a gate, a clock or
//! a pitch takes its new cable at once.
//!
//! Onsets live in a fixed set of slots, as releases do, so starting,
//! playing and ending one never allocates; a cable past them steps.

use super::cables::{moved_to, Fresh, Previous};
use super::ramps::{progress, ramp_frames, Slots, DEFAULT_FRAMES};
use super::SignalGraph;
use indexmap::IndexMap;

use crate::invention::runtime::ModuleInstance;

/// The most cables ramping in at once.
const MAX_ONSETS: usize = 64;

/// The most ports unpatched where their module plays the departure, at
/// one sample.
const MAX_DEPARTED: usize = 16;

/// One cable ramping into or out of one input.
#[derive(Clone, Copy, Default)]
struct Onset {
    module: usize,
    port: usize,
    /// The cable's source module, in the graph's order, and output port.
    source: (usize, usize),
    /// The sample the ramp started at.
    start: u64,
    /// Whether `source` indexes the installed topology's module order:
    /// false between an install's module remap and its source remap.
    current: bool,
    /// Ramping out, from `level`, rather than in from 0.
    falling: bool,
    /// A falling cable's gain as it began to fall.
    level: f32,
}

impl Onset {
    /// The cable's gain at `sample` of a ramp `frames` long: one step of it
    /// already taken at its first sample, at its end from its last on.
    #[inline]
    fn gain(&self, sample: u64, frames: u64) -> f32 {
        let risen = progress(self.start, sample, frames);
        if self.falling {
            self.level * (1.0 - risen)
        } else {
            risen
        }
    }

    /// What of the cable the input last heard by sample `now`.
    #[inline]
    fn heard(&self, now: u64, frames: u64) -> f32 {
        match (now > self.start, self.falling) {
            (true, _) => self.gain(now - 1, frames),
            (false, true) => self.level,
            (false, false) => 0.0,
        }
    }
}

/// The cables ramping into a graph's inputs.
pub(crate) struct Onsets {
    slots: Slots<Onset, MAX_ONSETS>,
    frames: u64,
    /// The ports (module, port) unpatched at sample `departed_at` whose
    /// module plays the departure itself (an input without a rest, see
    /// [`crate::Module::input_rest`]).
    departed: Slots<(usize, usize), MAX_DEPARTED>,
    departed_at: u64,
}

impl Default for Onsets {
    fn default() -> Self {
        Self {
            slots: Slots::default(),
            frames: DEFAULT_FRAMES,
            departed: Slots::default(),
            departed_at: 0,
        }
    }
}

impl Onsets {
    /// Times onsets for `sample_rate`, as releases are.
    pub(super) fn set_sample_rate(&mut self, sample_rate: u32) {
        self.frames = ramp_frames(sample_rate);
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Starts ramping the cable from `source` into `port` of `module` at
    /// sample `now`, or reports there is no room.
    fn begin(&mut self, module: usize, port: usize, source: (usize, usize), now: u64) -> bool {
        self.slots.push(Onset {
            module,
            port,
            source,
            start: now,
            current: true,
            falling: false,
            level: 0.0,
        })
    }

    /// Starts ramping the cable from `source` out of `port` of `module` at
    /// sample `now`, from `level` of it, or reports there is no room.
    fn fall(
        &mut self,
        module: usize,
        port: usize,
        source: (usize, usize),
        level: f32,
        now: u64,
    ) -> bool {
        self.slots.push(Onset {
            module,
            port,
            source,
            start: now,
            current: true,
            falling: true,
            level,
        })
    }

    /// Ends the ramp of one cable from `source` (in the order the onset's
    /// source is in) into `port` of `module`, returning what of it the
    /// input last heard by `now`: 1 for a cable not ramping.
    pub(super) fn take(
        &mut self,
        module: usize,
        port: usize,
        source: (usize, usize),
        now: u64,
    ) -> f32 {
        self.take_if(module, port, source, now, |_| true)
    }

    /// [`Self::take`], of a rising onset `also` picks among those of the
    /// cable: 1 when it picks none, as for a cable not ramping.
    fn take_if(
        &mut self,
        module: usize,
        port: usize,
        source: (usize, usize),
        now: u64,
        also: impl Fn(&Onset) -> bool,
    ) -> f32 {
        let found = self.slots.take_first(|onset| {
            !onset.falling
                && onset.module == module
                && onset.port == port
                && onset.source == source
                && also(onset)
        });
        found.map_or(1.0, |onset| onset.heard(now, self.frames))
    }

    /// Forgets every ramp into or out of `port` of `module`, returning what
    /// the input last heard by `now` of the cables falling out of it, by
    /// what each last carried in `carry` (in the order their sources are).
    pub(super) fn cancel_port(
        &mut self,
        module: usize,
        port: usize,
        carry: &[Vec<f32>],
        now: u64,
    ) -> f32 {
        let mut falling = 0.0;
        self.slots.retain_mut(|onset| {
            let kept = onset.module != module || onset.port != port;
            if !kept && onset.falling {
                falling += carried(carry, onset.source) * onset.heard(now, self.frames);
            }
            kept
        });
        falling
    }

    /// Notes that `port` of `module` was unpatched at sample `now` and its
    /// module plays the departure. Past the room, it is not noted.
    pub(super) fn depart(&mut self, module: usize, port: usize, now: u64) {
        if now != self.departed_at {
            self.departed.clear();
            self.departed_at = now;
        }
        self.departed.push((module, port));
    }

    /// Whether `port` of `module` was unpatched at sample `now`, nothing
    /// having played since, with its module playing the departure: patched
    /// again, the module carries on from where it was, as if never
    /// unpatched, so a ramp from silence would dip.
    fn departed(&self, module: usize, port: usize, now: u64) -> bool {
        now == self.departed_at && self.departed.contains(&(module, port))
    }

    /// Moves every onset to its module's index in a new module order,
    /// dropping those of modules `new_of` does not carry over. Their
    /// sources stay in the old order until [`Self::remap_sources`].
    pub(super) fn remap_modules(&mut self, new_of: impl Fn(usize) -> Option<usize>) {
        let moved = |module: &mut usize| new_of(*module).map(|new| *module = new).is_some();
        self.departed.retain_mut(|(module, _)| moved(module));
        self.slots.retain_mut(|onset| {
            onset.current = false;
            moved(&mut onset.module)
        });
    }

    /// Moves each onset's source to where `source_of` puts it, dropping
    /// those whose source is gone.
    pub(super) fn remap_sources(&mut self, source_of: impl Fn(usize) -> Option<usize>) {
        self.slots.retain_mut(|onset| {
            if !onset.current {
                let Some(from) = source_of(onset.source.0) else {
                    return false;
                };
                onset.source.0 = from;
                onset.current = true;
            }
            true
        });
    }

    /// Forgets every onset.
    pub(super) fn clear(&mut self) {
        self.slots.clear();
        self.departed.clear();
    }
}

/// What output `port` of module `source` last carried, by `carry`.
fn carried(carry: &[Vec<f32>], (source, port): (usize, usize)) -> f32 {
    carry
        .get(source)
        .and_then(|ports| ports.get(port))
        .copied()
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

impl SignalGraph {
    /// Hands each falling cable whose source is gone, rebuilt afresh by
    /// `fresh`, or no longer runs ahead of its input's module, to a glide
    /// out from what it last carried by `carry`, and ends the ramp of each
    /// rising one whose route now reads another frame than its ramp would
    /// (a back edge), so it is heard whole. The onsets' sources are in the
    /// order of `retired`, the modules an install replaced, or the graph's
    /// own order without one. Before an install resets any input.
    pub(super) fn settle_falling(
        &mut self,
        carry: &[Vec<f32>],
        retired: Option<&IndexMap<String, ModuleInstance>>,
        fresh: Fresh,
    ) {
        let now = self.current_sample;
        let mut i = 0;
        while let Some(&onset) = self.onsets.slots.get(i) {
            let source = match retired {
                Some(retired) => moved_to(retired, &self.modules, onset.source.0),
                None => Some(onset.source.0),
            };
            let (groups, group_of) = (&self.topology.process_groups, &self.topology.group_of);
            let kept = match (onset.falling, source) {
                // A rebuilt source plays something new: what the cable
                // last carried glides out instead.
                (true, Some(source)) => {
                    !fresh.is(source) && runs_ahead(groups, group_of, source, onset.module)
                }
                (true, None) => false,
                // A rising cable unpatched, or whose source is gone, is
                // lost with its route (see `take`).
                (false, Some(source)) => {
                    let mut routes = self.topology.routes_into(onset.module).iter();
                    let route = routes.find(|route| {
                        route.to_port == onset.port
                            && (route.from_module, route.from_port) == (source, onset.source.1)
                    });
                    route.is_none_or(|route| reads_alongside(groups, group_of, route, onset.module))
                }
                (false, None) => true,
            };
            if kept {
                i += 1;
                continue;
            }
            if !onset.falling {
                self.onsets.slots.swap_remove(i);
                continue;
            }
            let from = carried(carry, onset.source) * onset.heard(now, self.onsets.frames);
            self.onsets.slots.swap_remove(i);
            self.glide_out(onset.module, onset.port, from);
        }
    }

    /// Whether input `port` of module `mi` fades in.
    pub(super) fn fades_in(&self, mi: usize, port: usize) -> bool {
        self.modules
            .get_index(mi)
            .is_some_and(|(_, inst)| inst.module().input_fades_in(port))
    }

    /// Ramps in each cable into input `port` of module `mi` that
    /// `previous`, its connections before the edit, lacks (see
    /// [`super::cables`]), when the port fades in. Returns whether any new
    /// cable steps in instead: the port does not fade in, there is no room,
    /// or it is a back edge.
    pub(super) fn ramp_in(&mut self, mi: usize, port: usize, previous: Previous) -> bool {
        let now_sample = self.current_sample;
        let fades = self.ramps_in_now(mi, port);
        let now = self.topology.routes_into(mi);
        let mut stepped = false;
        for (k, new) in now.iter().enumerate() {
            if new.to_port != port || previous.before(&self.modules, now, k).is_some() {
                continue;
            }
            // A back edge reads another frame than the ramp would play.
            let alongside = reads_alongside(
                &self.topology.process_groups,
                &self.topology.group_of,
                new,
                mi,
            );
            if !fades || !alongside {
                stepped = true;
                continue;
            }
            let source = (new.from_module, new.from_port);
            stepped |= !self.onsets.begin(mi, port, source, now_sample);
        }
        stepped
    }

    /// Plays frames `from..from + frames` of the segment of each cable
    /// ramping into or out of module `module`'s inputs, at its frame 0: the
    /// routes summed a rising cable whole, so what it is not yet heard at
    /// comes off; a falling cable is no route, so what it is still heard at
    /// goes on. A port's ramps are summed before they reach its input, so
    /// two cables carrying the same signal, one rising as the other falls,
    /// cancel exactly and the input is the routes' own sum, bit for bit.
    pub(super) fn play_onsets(&mut self, module: usize, from: usize, frames: usize) {
        let first = self.segment.start + from as u64;
        let length = self.onsets.frames;
        let slots = &self.onsets.slots[..];
        let ours = |j: usize, port: usize| slots[j].module == module && slots[j].port == port;
        let Some((_, inst)) = self.modules.get_index_mut(module) else {
            return;
        };
        for i in 0..slots.len() {
            let port = slots[i].port;
            // Each port once, from its first ramp.
            if slots[i].module != module || (0..i).any(|j| ours(j, port)) {
                continue;
            }
            let input = inst.module_mut().input_block_mut(port);
            for (k, x) in input[..frames].iter_mut().enumerate() {
                let sample = first + k as u64;
                let mut ramps = 0.0;
                for onset in slots[i..]
                    .iter()
                    .filter(|o| o.module == module && o.port == port)
                {
                    let (source, out) = onset.source;
                    let at = out * self.topology.block_capacity + from + k;
                    let Some(&value) = self.topology.out_bufs.get(source).and_then(|b| b.get(at))
                    else {
                        continue;
                    };
                    // A rising cable is in the routes' sum, a falling one not.
                    let gain = onset.gain(sample, length);
                    ramps += value * if onset.falling { gain } else { gain - 1.0 };
                }
                *x += ramps;
            }
        }
    }

    /// Ends each ramp that has played out by the end of the block.
    pub(super) fn finish_onsets(&mut self) {
        let (now, frames) = (self.current_sample, self.onsets.frames);
        (self.onsets.slots).retain_mut(|onset| now < onset.start + frames);
    }
}

mod order;
mod renew;

use order::{reads_alongside, runs_ahead};

#[cfg(test)]
mod tests;
