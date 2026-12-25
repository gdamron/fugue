//! How a graph runs a feedback group over a block, and how a module's
//! cables are summed and its outputs kept: one schedule for the main graph
//! and for a development's inner graph (see [`Schedule`]). Each graph's own
//! step decides what else happens around a module. Allocation-, lock- and
//! free-free.

use super::chunks::Chunks;
use super::ProcessGroup;
use crate::control_request::FrameScope;
use crate::Module;

/// What a module does with the frames of a [`Span`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pass {
    /// Processes them.
    Process,
    /// Plays them from its history, as a chunk's cut does first. It hears
    /// its cables only when it `reads` any as it emits.
    Emit { reads: bool },
    /// Takes in what its cables carry and puts nothing out, as a chunk's
    /// cut does last.
    Absorb,
}

impl Pass {
    /// Whether the module's cables are summed into its inputs first.
    #[inline]
    pub(crate) fn hears(self) -> bool {
        self != Self::Emit { reads: false }
    }

    /// Has `module` play `frames` frames from its inputs' frame 0.
    #[inline(always)]
    pub(crate) fn play(self, module: &mut dyn Module, frames: usize) {
        match self {
            Self::Process => {
                module.process(frames);
            }
            Self::Emit { .. } => module.emit(frames),
            Self::Absorb => module.absorb(frames),
        }
    }
}

/// The frames of a block a module runs as a block of its own.
#[derive(Clone, Copy)]
pub(crate) struct Span {
    pub(crate) from: usize,
    pub(crate) frames: usize,
    /// Whether a back-edge carries the frame before, as in a loop run a
    /// frame at a time.
    pub(crate) late: bool,
}

impl Span {
    /// Frames `from..from + frames`, every cable heard at once.
    #[inline]
    pub(crate) fn new(from: usize, frames: usize) -> Self {
        Self {
            from,
            frames,
            late: false,
        }
    }
}

/// A graph that runs its feedback groups on the shared schedule.
pub(crate) trait Schedule {
    /// Process group `group`.
    fn group(&self, group: usize) -> &ProcessGroup;

    /// Runs module `module` over `span`: its cables summed into its inputs
    /// if `pass` hears them, then `pass`, then its outputs kept, unless it
    /// absorbs. To be inlined always, as the functions here that work on its
    /// samples are: a loop run a frame at a time takes this step for every
    /// member and frame, and is dearer where its one-frame span is not a
    /// constant (the `control_scheduler` example by 30%).
    fn step(&mut self, module: usize, span: Span, pass: Pass);

    /// Has the back-edges from the held outputs of group `group` carry what
    /// their modules hold now, in place of what they last put out: a module
    /// just built, or whose events applied late, holds another value.
    fn recall_held(&mut self, group: usize);

    /// Runs feedback group `group` over `frames` frames: in the chunks it is
    /// planned in (see [`super::chunks`]) if `chunked`, else, or when it has
    /// no plan, sample by sample. A development has it not `chunked` where
    /// a member writes inside the loop; the main graph plans no such loop.
    #[inline]
    fn run_loop(&mut self, group: usize, frames: usize, chunked: bool) {
        let plan = self.group(group).chunks.as_ref().filter(|_| chunked);
        match plan.map(|chunks| chunks.frames) {
            None => self.run_samples(group, frames),
            // Apart, so that a span of one frame compiles to no loops.
            Some(1) => self.run_chunks(group, frames, 1),
            Some(chunk) => self.run_chunks(group, frames, chunk),
        }
    }

    /// Runs a loop sample by sample, each member in its per-sample order, so
    /// a back-edge is heard a sample late whatever the block size.
    #[inline]
    fn run_samples(&mut self, group: usize, frames: usize) {
        self.recall_held(group);
        for from in 0..frames {
            let _frame_zero = FrameScope::frame(from);
            let span = Span {
                from,
                frames: 1,
                late: true,
            };
            for k in 0..self.group(group).members.len() {
                let module = self.group(group).members[k];
                self.step(module, span, Pass::Process);
            }
        }
    }

    /// Runs a loop in chunks of `chunk` frames: for each, the cuts emit from
    /// their history, the rest process in order, and the cuts absorb what
    /// the rest put out. Every cable of the loop is heard in the same chunk,
    /// so the loop is exactly as long as its delays.
    #[inline(always)]
    fn run_chunks(&mut self, group: usize, frames: usize, chunk: usize) {
        let (cuts, rest) = (
            plan(self.group(group)).cuts.len(),
            plan(self.group(group)).rest.len(),
        );
        let mut from = 0;
        while from < frames {
            let span = Span::new(from, chunk.min(frames - from));
            let _frame_zero = FrameScope::frame(from);
            for k in 0..cuts {
                let cut = plan(self.group(group)).cuts[k];
                let reads = cut.emit_reads;
                self.step(cut.module, span, Pass::Emit { reads });
            }
            for k in 0..rest {
                let module = plan(self.group(group)).rest[k];
                self.step(module, span, Pass::Process);
            }
            for k in 0..cuts {
                let module = plan(self.group(group)).cuts[k].module;
                self.step(module, span, Pass::Absorb);
            }
            from += span.frames;
        }
    }
}

/// The chunks of a loop planned in them.
#[inline]
fn plan(group: &ProcessGroup) -> &Chunks {
    group.chunks.as_ref().expect("a loop planned in chunks")
}

/// Sums what a cable carries into input `port` of `module`, from its frame
/// 0. The `first` cable into an input writes over what it held, from zero as
/// the sum it starts does: a lone negative zero is heard as zero.
#[inline(always)]
pub(crate) fn hear(module: &mut dyn Module, port: usize, first: bool, carried: &[f32]) {
    let input = &mut module.input_block_mut(port)[..carried.len()];
    if first {
        for (heard, value) in input.iter_mut().zip(carried) {
            *heard = 0.0 + value;
        }
    } else {
        for (heard, value) in input.iter_mut().zip(carried) {
            *heard += value;
        }
    }
}

/// What a graph's modules have put out, by module.
#[derive(Clone, Copy)]
pub(crate) struct Played<'a> {
    /// This block, port by port: `block[module][port * stride + frame]`.
    pub(crate) block: &'a [Vec<f32>],
    /// The last sample of the block before, by port.
    pub(crate) before: &'a [Vec<f32>],
    pub(crate) stride: usize,
}

impl<'a> Played<'a> {
    /// What a cable from output `port` of `module` carries over `span`: a
    /// back-edge (`delayed`), the frame before where the span has it late.
    #[inline(always)]
    pub(crate) fn carried(
        self,
        (module, port): (usize, usize),
        delayed: bool,
        span: Span,
    ) -> &'a [f32] {
        let mut start = port * self.stride + span.from;
        if span.late && delayed {
            if span.from == 0 {
                return std::slice::from_ref(&self.before[module][port]);
            }
            start -= 1;
        }
        let block = &self.block[module];
        // One bounds check, not two, for every cable of a loop run a frame
        // at a time.
        if span.frames == 1 {
            return std::slice::from_ref(&block[start]);
        }
        &block[start..start + span.frames]
    }
}

/// Keeps what `module` put out over `span` in `kept`, its `ports` outputs of
/// `stride` frames each.
#[inline(always)]
pub(crate) fn keep_outputs(
    module: &dyn Module,
    kept: &mut [f32],
    ports: usize,
    stride: usize,
    span: Span,
) {
    for port in 0..ports {
        let start = port * stride + span.from;
        let played = module.output_block(port);
        // As in `Played::carried`.
        if span.frames == 1 {
            kept[start] = played[0];
        } else {
            kept[start..start + span.frames].copy_from_slice(&played[..span.frames]);
        }
    }
}

/// Keeps the last sample each output put out in a block of `frames`, which a
/// back-edge carries at the next block's frame 0.
#[inline]
pub(crate) fn keep_last(before: &mut [f32], block: &[f32], stride: usize, frames: usize) {
    for (port, last) in before.iter_mut().enumerate() {
        *last = block[port * stride + frames - 1];
    }
}
