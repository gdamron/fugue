//! Audio-thread block processing for the [`SignalGraph`].

use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

use super::conditions::Segment;
use super::schedule::{hear, keep_last, keep_outputs, Pass, Played, Schedule, Span};
use super::{ProcessGroup, SignalGraph};
use crate::audio_thread::AudioThreadScope;
use crate::control_request::{flush_staged, take_automation, FrameScope};
use crate::flush_to_zero::FlushToZeroScope;
use crate::invention::development::rest::budget::WarmBudgetScope;
use crate::payload::RenderScope;

impl SignalGraph {
    /// Processes a block of `frames` frames (`frames == left.len() == right.len()`,
    /// always `<= block_size`), mixing all sink outputs into `left`/`right`.
    ///
    /// Process groups run in topological order: acyclic modules a whole block at
    /// a time, feedback cycles in chunks of their shortest declared delay
    /// (see [`super::chunks`]) or else sample-by-sample. Zero heap
    /// allocations on a graph compiled before it plays, as a publication's
    /// is; one that is not, or an install that falls back to recompiling
    /// (counted in the backend's diagnostics), compiles here and allocates.
    ///
    /// The block runs as segments split at each pending control request's
    /// sample (see [`super::requests`]); with none due it is one segment.
    /// All of it runs inside an [`AudioThreadScope`], so debug builds catch
    /// a payload dropped, or control-only code reached, from here, and
    /// inside a [`FlushToZeroScope`], so no module spends the block on
    /// subnormal numbers. Every live backend and every offline render
    /// renders through here.
    ///
    /// A zero-length block takes up publications, input writes and requests
    /// as any block start does and applies the requests due at the current
    /// sample, but runs no module and advances no time: how a backend with
    /// no clock settles what was submitted (`NullBackend`). Device streams
    /// and offline renders never ask for one.
    ///
    /// A paused graph plays out its fade and then holds (see
    /// [`super::pause`]): each block it holds runs as a zero-length block
    /// does and renders silence.
    ///
    /// A panic in a module fails the graph on its way out, keeping all it
    /// held for teardown (see [`super::unwind`]): every later block renders
    /// silence and touches nothing.
    pub(crate) fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        let _audio_thread = AudioThreadScope::enter();
        let _flush_to_zero = FlushToZeroScope::enter();
        let _rendering = RenderScope::enter();
        if self.failed {
            left.fill(0.0);
            right.fill(0.0);
            return;
        }
        let rendered = catch_unwind(AssertUnwindSafe(|| self.render_block(left, right)));
        if let Err(panic) = rendered {
            self.fail();
            self.keep_caught();
            resume_unwind(panic);
        }
    }

    /// [`Self::process_block`] on a graph that has not failed.
    fn render_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        // Read before the requests are taken, so a write submitted before a
        // pause or resume is taken in the block that sees it: a write made
        // while held and then resumed applies before the first frame plays.
        let paused = self.transport.pause_requested();
        // What resting instances owe as they wake, once a callback however
        // many segments it splits into, catch-ups for writes included (see
        // the budget). Entered before an edit installs, so voices a count
        // change adds are admitted against it too.
        let warm_budget = WarmBudgetScope::enter(self.warm_owed);
        self.ensure_process_order();

        let frames = left
            .len()
            .min(right.len())
            .min(self.topology.block_capacity);
        // A paused graph plays only what is left of its fade out, and holds
        // as a zero-length block once it has faded: silence for the rest.
        let frames = self.pause.frames_to_play(paused, frames);
        left[frames..].fill(0.0);
        right[frames..].fill(0.0);
        if frames == 0 {
            self.apply_due_requests(0);
        }
        let mut start = 0;
        while start < frames {
            let end = start + self.apply_due_requests(frames - start);
            // After the segment's requests, so an edit or a tempo change
            // that landed on its first sample (a timed one, on a bar line
            // and so on a clock edge) sizes the next gate.
            if std::mem::take(&mut self.clock_steps_stale) | self.tempo_changed() {
                self.expect_clock_steps();
            }
            self.process_segment(&mut left[start..end], &mut right[start..end]);
            self.tap_notes(end - start);
            self.tap_outputs(end - start);
            if let Some(watch) = &mut self.end_watch {
                watch.record(
                    &self.topology.out_bufs,
                    self.topology.block_capacity,
                    end - start,
                );
            }
            start = end;
        }
        if !self.releases.is_empty() {
            self.finish_releases();
        }
        if !self.onsets.is_empty() {
            self.finish_onsets();
        }
        // Every module has processed; what a zero-length block, or a module
        // that did not, left staged applies before the block is read back.
        self.flush_all_staged();
        self.transport.publish(self.current_sample);
        // Held by a pause, no instance slept through this callback, and
        // those resting owe what they did, with any admitted as an edit
        // installed while held.
        if frames > 0 {
            self.warm_owed = warm_budget.owed();
        } else {
            self.warm_owed = self.warm_owed.saturating_add(warm_budget.admitted());
        }
    }

    /// Processes `left.len()` frames (`== right.len()`, at least one) from
    /// the current sample, as one block: every module's input and output
    /// buffers start at frame 0 again, and the feedback carry is stored at
    /// the end, so the next segment continues sample for sample.
    fn process_segment(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len();
        // Where a scheduler's entries fall (see `control_request::hold`).
        let _frame_zero = FrameScope::enter(self.current_sample);
        self.segment = Segment {
            start: self.current_sample,
            frames,
            computed: 0,
        };
        self.current_sample += frames as u64;

        // Requests timed by a condition apply as their target computes
        // (see `super::conditions`), and so do tables played on edges (see
        // `super::edges`); with none waiting, nothing looks.
        let conditioned = self.conditions_waiting() || self.edges_playing();
        for g in 0..self.topology.process_groups.len() {
            if self.topology.process_groups[g].feedback {
                if conditioned {
                    for m in 0..self.topology.process_groups[g].members.len() {
                        self.apply_conditions_on(self.topology.process_groups[g].members[m]);
                    }
                }
                self.run_loop(g, frames, true);
            } else {
                let module_idx = self.topology.process_groups[g].members[0];
                if !conditioned {
                    self.process_span(module_idx, 0, frames);
                } else if self.topology.sink_indices.contains(&module_idx) {
                    self.apply_conditions_on(module_idx);
                    self.process_span(module_idx, 0, frames);
                } else {
                    self.process_conditioned(module_idx, frames);
                }
            }
            self.segment.computed = g + 1;
        }
        if conditioned {
            self.read_conditions();
            self.commit_edges();
        }

        let non_finite_samples = self.mix_sinks(left, right);

        // Fade it while a pause or resume fades, before the observers read
        // it, so they read what is heard.
        self.pause.fade(&mut left[..frames], &mut right[..frames]);

        // Hand the mixed block to the master observers. Lock-free and
        // allocation-free.
        self.master
            .observe(left, right, frames, self.current_sample, non_finite_samples);

        self.store_carry(frames);
    }

    /// Mixes what the sinks put out into `left` and `right`, at equal power,
    /// and returns their counts of samples that were not finite, summed.
    #[inline]
    fn mix_sinks(&self, left: &mut [f32], right: &mut [f32]) -> u64 {
        let frames = left.len();
        for i in 0..frames {
            left[i] = 0.0;
            right[i] = 0.0;
        }
        let sink_count = self.topology.sink_indices.len();
        let mut non_finite_samples = 0;
        for si in 0..sink_count {
            let sink_idx = self.topology.sink_indices[si];
            if let Some((_, inst)) = self.modules.get_index(sink_idx) {
                if let Some((l, r)) = inst.sink_block() {
                    for i in 0..frames {
                        left[i] += l[i];
                        right[i] += r[i];
                    }
                }
                non_finite_samples += inst.non_finite_samples();
            }
        }
        if sink_count > 1 {
            let gain = 1.0 / (sink_count as f32).sqrt();
            for i in 0..frames {
                left[i] *= gain;
                right[i] *= gain;
            }
        }
        non_finite_samples
    }

    /// Processes a single acyclic module over frames `from..to` of the
    /// segment (all of it but where a request splits it, see
    /// [`Self::process_conditioned`]), as a block of its own.
    pub(super) fn process_span(&mut self, module_idx: usize, from: usize, to: usize) {
        // A span after the first starts at its own frame 0.
        let _frame_zero = (from > 0).then(|| FrameScope::frame(from));
        self.step(module_idx, Span::new(from, to - from), Pass::Process);
    }

    /// Fills module `module_idx`'s connected inputs with what the routes
    /// feeding them carry over `span`, then plays the cables ramping into
    /// and out of them.
    #[inline(always)]
    fn gather_inputs(&mut self, module_idx: usize, span: Span) {
        let topology = &self.topology;
        let Some((_, inst)) = self.modules.get_index_mut(module_idx) else {
            return;
        };
        let module = inst.module_mut();
        let played = Played {
            block: &topology.out_bufs,
            before: &topology.out_prev,
            stride: topology.block_capacity,
        };
        for route in &topology.compiled_routes[module_idx] {
            let source = (route.from_module, route.from_port);
            let carried = played.carried(source, route.delayed, span);
            hear(module, route.to_port, route.first, carried);
        }
        if !self.onsets.is_empty() {
            self.play_onsets(module_idx, span.from, span.frames);
        }
        if !self.releases.is_empty() {
            self.play_releases(module_idx, span.from, span.frames);
        }
    }

    /// Records the final sample of each module output port for the next block's
    /// frame-0 delayed feedback reads: every module's, since an edit can make
    /// any of them the source of a back-edge.
    fn store_carry(&mut self, frames: usize) {
        let topology = &mut self.topology;
        for (before, block) in topology.out_prev.iter_mut().zip(&topology.out_bufs) {
            keep_last(before, block, topology.block_capacity, frames);
        }
    }
}

impl Schedule for SignalGraph {
    #[inline]
    fn group(&self, group: usize) -> &ProcessGroup {
        &self.topology.process_groups[group]
    }

    #[inline]
    fn recall_held(&mut self, group: usize) {
        let topology = &mut self.topology;
        for &(module, port) in &topology.process_groups[group].held {
            let instance = self.modules.get_index(module);
            let held = instance.and_then(|(_, inst)| inst.module().held_output(port));
            if let Some(held) = held {
                topology.out_prev[module][port] = held;
            }
        }
    }

    #[inline(always)]
    fn step(&mut self, module_idx: usize, span: Span, pass: Pass) {
        if pass.hears() {
            self.gather_inputs(module_idx, span);
        }
        let Some((_, inst)) = self.modules.get_index_mut(module_idx) else {
            return;
        };
        let module = inst.module_mut();
        if pass != Pass::Absorb {
            // Its requests' writes, then the automation written after them.
            if let Some(drain) = &mut self.requests {
                flush_staged(module, &mut drain.pending.outcomes);
            }
            take_automation(module);
        }
        pass.play(module, span.frames);
        if pass != Pass::Absorb {
            let topology = &mut self.topology;
            let ports = topology.out_counts[module_idx];
            let kept = &mut topology.out_bufs[module_idx];
            keep_outputs(module, kept, ports, topology.block_capacity, span);
        }
    }
}

#[cfg(test)]
mod tests;
