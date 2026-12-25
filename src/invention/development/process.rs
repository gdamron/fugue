//! Audio-thread processing of a development's inner graph, on the main
//! graph's schedule (see `crate::invention::graph::schedule`): each acyclic
//! module runs a whole block at a time, a loop through a declared delay in
//! chunks of it, and any other loop sample by sample. Allocation-, lock-
//! and free-free.

use super::compiled_graph::{CompiledDevelopmentGraph, Source};
use super::rest::{warming, WarmingScope};
use super::DevelopmentModule;
use crate::control_request::take_automation;
use crate::invention::graph::schedule::{
    hear, keep_last, keep_outputs, Pass, Played, Schedule, Span,
};
use crate::invention::graph::ProcessGroup;
use crate::MAX_BLOCK;

impl DevelopmentModule {
    /// Processes the inner graph for `frames` frames (at most `MAX_BLOCK`),
    /// from the development's input buffers to its output buffers.
    pub(super) fn process_graph(&mut self, frames: usize) {
        let mut instance = Instance {
            graph: &mut self.graph,
            inputs: &self.input_buffers,
            warming: warming(),
        };
        instance.run(frames);

        // Copy the exposed outputs out.
        for oi in 0..self.outputs.len() {
            let from = self.outputs[oi].module_index;
            let base = self.outputs[oi].port_index * MAX_BLOCK;
            self.output_buffers[oi][..frames]
                .copy_from_slice(&self.graph.out_bufs[from][base..base + frames]);
        }
    }

    /// Wakes a resting instance: moves what keeps time on and warms up
    /// what settles, in blocks of `block`, so it is where it would have been
    /// had it never rested.
    pub(super) fn catch_up(&mut self, block: usize) {
        let warm = self.rest.wake(&mut self.graph, &mut self.warm_inputs);
        self.warm_up(warm, block);
    }

    /// Before a write lands: a resting instance catches up first, on the
    /// values it rested with, so the write takes effect from now and never
    /// on the frames it slept through.
    pub(super) fn wake_for_write(&mut self) {
        self.rest.dirty = true;
        if self.rest.resting {
            self.catch_up(MAX_BLOCK);
        }
    }

    /// Runs what the warm-up replays (see `super::rest`) silently over the
    /// last `frames` frames of a rest, from the inputs as they held, in
    /// blocks of `block` but never under [`WARM_CHUNK`]: its outputs are
    /// not heard, and the automation waiting is left for the block that
    /// woke it.
    pub(super) fn warm_up(&mut self, frames: u64, block: usize) {
        let block = block.clamp(WARM_CHUNK, MAX_BLOCK) as u64;
        let _warming = WarmingScope::enter();
        let mut left = frames;
        while left > 0 {
            let n = left.min(block) as usize;
            self.graph.current_sample += n as u64;
            let mut instance = Instance {
                graph: &mut self.graph,
                inputs: &self.warm_inputs,
                warming: true,
            };
            // An instance that rests holds no feedback loop, so what it
            // replays runs a block at a time with no carry to store.
            for &m in self.rest.replay.order() {
                instance.run_block(m, n);
            }
            left -= n as u64;
        }
    }
}

/// The shortest block a warm-up runs in: an instance woken in a short
/// segment, or sample by sample in a feedback loop, does not pay a
/// module's per-block work for every frame it warms up.
const WARM_CHUNK: usize = 64;

/// A development's inner graph and the inputs it plays from.
struct Instance<'a> {
    graph: &'a mut CompiledDevelopmentGraph,
    inputs: &'a [[f32; MAX_BLOCK]],
    /// Whether it is warming up: the automation waiting is then left for
    /// the block that woke it.
    warming: bool,
}

impl Instance<'_> {
    /// Runs every group over `frames` frames.
    fn run(&mut self, frames: usize) {
        self.graph.current_sample += frames as u64;

        for gi in 0..self.graph.group_order.len() {
            let group = self.graph.group_order[gi];
            if self.graph.groups[group].feedback {
                // Members written from inside the loop hear each write on
                // its own sample.
                let chunked = !self.graph.written_within[group];
                self.run_loop(group, frames, chunked);
            } else {
                let module = self.graph.groups[group].members[0];
                self.run_block(module, frames);
            }
        }

        if frames > 0 {
            self.store_carry(frames);
        }
    }

    /// Runs acyclic module `module` over the whole block.
    fn run_block(&mut self, module: usize, frames: usize) {
        self.step(module, Span::new(0, frames), Pass::Process);
    }

    /// Records each feedback member's last output sample, which a back-edge
    /// reads at the next call's frame 0. Its groups never change, so no
    /// other module's is read.
    fn store_carry(&mut self, frames: usize) {
        let graph = &mut *self.graph;
        for group in graph.groups.iter().filter(|group| group.feedback) {
            for &m in &group.members {
                keep_last(
                    &mut graph.out_prev[m],
                    &graph.out_bufs[m],
                    MAX_BLOCK,
                    frames,
                );
            }
        }
    }
}

impl Schedule for Instance<'_> {
    #[inline]
    fn group(&self, group: usize) -> &ProcessGroup {
        &self.graph.groups[group]
    }

    #[inline]
    fn recall_held(&mut self, group: usize) {
        let graph = &mut *self.graph;
        for &(module, port) in &graph.groups[group].held {
            if let Some(held) = graph.modules[module].module().held_output(port) {
                graph.out_prev[module][port] = held;
            }
        }
    }

    #[inline(always)]
    fn step(&mut self, m: usize, span: Span, pass: Pass) {
        let graph = &mut *self.graph;
        let module = graph.modules[m].module_mut();
        if pass.hears() {
            let played = Played {
                block: &graph.out_bufs,
                before: &graph.out_prev,
                stride: MAX_BLOCK,
            };
            for route in &graph.routes[m] {
                let carried = match route.source {
                    Source::Module { module, port } => {
                        played.carried((module, port), route.delayed, span)
                    }
                    Source::Input(input) => &self.inputs[input][span.from..span.from + span.frames],
                };
                hear(module, route.to_port, route.first, carried);
            }
        }
        if pass != Pass::Absorb && !self.warming {
            take_automation(module);
        }
        pass.play(module, span.frames);
        if pass != Pass::Absorb {
            let (kept, ports) = (&mut graph.out_bufs[m], graph.out_counts[m]);
            keep_outputs(module, kept, ports, MAX_BLOCK, span);
        }
    }
}
