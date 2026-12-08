//! Resting: a development instance that nothing it plays can be heard from
//! is not processed until something could change that.
//!
//! After each block it processes, an instance works through its inner
//! modules in process order and asks each the two halves of the rule (see
//! [`crate::traits::rest`]):
//!
//! - which of its outputs are certain to stay silent, and on which inputs
//!   staying quiet ([`Module::silent_while`](crate::Module::silent_while));
//! - whether skipping it changes what is heard later ([`Module::skip`](crate::Module::skip)):
//!   still or exact. A module that settles keeps the instance awake.
//!
//! It rests from the next block when every output it exposes is certain to
//! stay silent and every inner module can be skipped. While it rests its
//! outputs hold the zeros they last carried. It wakes, in the block it
//! must sound in, when:
//!
//! - an input its silence depends on carries anything but zero;
//! - an input an inner module needs held (an oscillator's pitch, an LFO's
//!   tempo) carries anything but the value it held;
//! - a write reaches it: direct, from an edit batch, or a payload
//!   (`dirty`), or an automation write waits in an inner module's slots.
//!
//! As it wakes, the modules that keep time move on by the frames it slept
//! ([`Module::advance`](crate::Module::advance)). The block that woke it then plays as if it had
//! never rested.
//!
//! An instance never rests when it exposes no outputs, or holds a sink, a
//! module that writes other modules' controls, a beat table or a feedback
//! loop.
//!
//! Whether instances rest is the render's choice ([`RestingScope`]), never
//! a document's. Allocation-, lock- and free-free on the audio thread: the
//! buffers are sized as the instance is built.

use std::cell::Cell;

use super::compiled_graph::{CompiledDevelopmentGraph, ExternalOutputRoute, Source};
use crate::factory::GraphModule;
use crate::traits::rest::{InputBounds, Ports, Skip};
use crate::MAX_BLOCK;

/// Whether instances rest when nothing says otherwise.
pub(crate) const DEFAULT_ON: bool = false;

thread_local! {
    static RESTING: Cell<bool> = const { Cell::new(DEFAULT_ON) };
}

/// Sets whether development instances rest for the renders on this thread
/// until dropped; scopes nest. Never allocates.
#[must_use = "the scope ends when this value is dropped"]
pub(crate) struct RestingScope {
    outer: bool,
}

impl RestingScope {
    pub(crate) fn enter(on: bool) -> Self {
        Self {
            outer: RESTING.with(|resting| resting.replace(on)),
        }
    }
}

impl Drop for RestingScope {
    fn drop(&mut self) {
        RESTING.with(|resting| resting.set(self.outer));
    }
}

/// Whether development instances rest on this thread now.
#[inline]
pub(crate) fn resting_on() -> bool {
    RESTING.with(Cell::get)
}

/// An instance's resting state and the scratch it decides with.
pub(super) struct Resting {
    /// Never rests: it exposes no outputs, or holds a sink, a module that
    /// writes controls, a beat table or a feedback loop.
    never: bool,
    pub(super) resting: bool,
    /// A write or `set_input` reached it since it last processed.
    pub(super) dirty: bool,
    /// The instance's inputs that must stay zero while it rests.
    quiet_inputs: Ports,
    /// The instance's inputs that must hold their value while it rests.
    steady_inputs: Ports,
    /// Each input's value as it went to rest.
    held: Box<[f32]>,
    /// Frames slept since it last woke.
    slept: u64,
    /// Per inner module: its outputs certain to stay silent, by bit.
    silent: Box<[u64]>,
    /// Per inner module: its outputs certain to hold their value, by bit.
    steady: Box<[u64]>,
    /// Per inner module: whether it moves on by `advance` as it wakes.
    exact: Box<[bool]>,
}

impl Resting {
    /// Control thread: allocates.
    pub(super) fn new(graph: &CompiledDevelopmentGraph, inputs: usize, outputs: usize) -> Self {
        let never = outputs == 0
            || inputs > 64
            || graph.groups.iter().any(|group| group.feedback)
            || graph.modules.iter().any(|m| {
                matches!(m, GraphModule::Sink(_))
                    || !m.module().control_targets().is_empty()
                    || m.module().beat_table().is_some()
            });
        let n = graph.modules.len();
        Self {
            never,
            resting: false,
            dirty: false,
            quiet_inputs: 0,
            steady_inputs: 0,
            held: vec![0.0; inputs].into_boxed_slice(),
            slept: 0,
            silent: vec![0; n].into_boxed_slice(),
            steady: vec![0; n].into_boxed_slice(),
            exact: vec![false; n].into_boxed_slice(),
        }
    }

    /// The inputs a resting instance wakes on: those that must stay quiet
    /// and those that must hold their value.
    pub(super) fn wake_inputs(&self) -> Ports {
        self.quiet_inputs | self.steady_inputs
    }

    /// The inputs a resting instance's silence depends on.
    pub(super) fn quiet_inputs(&self) -> Ports {
        self.quiet_inputs
    }

    /// While resting: whether this block's inputs, a write or an
    /// automation write wake it.
    pub(super) fn wakes(
        &self,
        inputs: &[[f32; MAX_BLOCK]],
        frames: usize,
        automation_waiting: bool,
    ) -> bool {
        if self.dirty || automation_waiting {
            return true;
        }
        let mut bits = self.quiet_inputs | self.steady_inputs;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let held = self.held[i];
            if inputs[i][..frames].iter().any(|&x| x != held) {
                return true;
            }
        }
        false
    }

    /// A block slept.
    pub(super) fn sleep(&mut self, frames: usize) {
        self.slept += frames as u64;
    }

    /// Adds `frames` to the frames slept: the instance was skipped by the
    /// instance holding it, which rested.
    pub(super) fn advance(&mut self, frames: u64) {
        self.slept += frames;
    }

    /// Wakes: moves the modules that keep time on by what was slept.
    pub(super) fn wake(&mut self, graph: &mut CompiledDevelopmentGraph) {
        let skipped = self.slept;
        if skipped > 0 {
            for (module, &exact) in graph.modules.iter_mut().zip(self.exact.iter()) {
                if exact {
                    module.module_mut().advance(skipped);
                }
            }
            graph.current_sample += skipped;
        }
        self.resting = false;
        self.slept = 0;
    }

    /// After a processed block: decides whether it rests from the next one.
    pub(super) fn consider(
        &mut self,
        graph: &CompiledDevelopmentGraph,
        inputs: &[[f32; MAX_BLOCK]],
        outputs: &[[f32; MAX_BLOCK]],
        routes: &[ExternalOutputRoute],
        frames: usize,
    ) {
        self.dirty = false;
        if self.never || frames == 0 {
            return;
        }
        // Silent from now on means silent now: most blocks stop here.
        if outputs
            .iter()
            .any(|block| block[..frames].iter().any(|&x| x != 0.0))
        {
            return;
        }
        if graph
            .modules
            .iter()
            .any(|m| m.module().automation_waiting())
        {
            return;
        }
        let Some((quiet, steady)) = self.classify(graph, inputs, frames) else {
            return;
        };
        let silent = routes.iter().all(|route| {
            route.port_index < 64 && self.silent[route.module_index] & (1 << route.port_index) != 0
        });
        if !silent {
            return;
        }
        for (held, block) in self.held.iter_mut().zip(inputs) {
            *held = block[frames - 1];
        }
        self.quiet_inputs = quiet;
        self.steady_inputs = steady;
        self.slept = 0;
        self.resting = true;
    }

    /// Classes every inner module in process order: what its outputs are
    /// certain of and how it is skipped. `None` when a module cannot be
    /// skipped; else the inputs that must stay quiet and those that must
    /// hold.
    fn classify(
        &mut self,
        graph: &CompiledDevelopmentGraph,
        inputs: &[[f32; MAX_BLOCK]],
        frames: usize,
    ) -> Option<(Ports, Ports)> {
        let (mut quiet, mut steady) = (0, 0);
        for &group in &graph.group_order {
            for &m in &graph.groups[group].members {
                let module = graph.modules[m].module();
                let bounds = Bounds {
                    rest: self,
                    graph,
                    inputs,
                    m,
                    frames,
                    held: Cell::new(0),
                };
                let skip = module.skip(&bounds);
                steady |= bounds.held.get();
                let needs_held = match skip {
                    // A module that settles needs running again as the
                    // instance wakes, which it does not do.
                    Skip::Never | Skip::Settles(_) => return None,
                    Skip::Still(ports) | Skip::Exact(ports) => ports,
                };
                // Whether every route in holds its value, and on which of
                // the instance's inputs.
                let (mut holds, mut holds_on) = (true, 0);
                for route in &graph.routes[m] {
                    let needed = needs_held & port_bit(route.to_port) != 0;
                    match route.source {
                        Source::Input(i) => {
                            holds_on |= 1 << i;
                            if needed {
                                steady |= 1 << i;
                            }
                        }
                        Source::Module { module, port } => {
                            let held = self.steady[module] & port_bit(port) != 0;
                            if needed && !held {
                                return None;
                            }
                            holds &= held;
                        }
                    }
                }
                self.exact[m] = matches!(skip, Skip::Exact(_));

                let mut silent = 0;
                for p in 0..graph.out_counts[m].min(64) {
                    if let Some(ports) = module.silent_while(p) {
                        if let Some(needs) = self.quiet_routes(graph, inputs, m, ports, frames) {
                            silent |= 1 << p;
                            quiet |= needs;
                        }
                    }
                }
                self.silent[m] = silent;
                // A still module fed only what holds plays what it played.
                self.steady[m] = match skip {
                    Skip::Still(_) if holds => {
                        steady |= holds_on;
                        u64::MAX
                    }
                    _ => silent,
                };
            }
        }
        Some((quiet, steady & !quiet))
    }

    /// Whether every route into module `m`'s ports in `ports` is certain to
    /// stay silent: from a silent output, or an input of the instance that
    /// carried only zeros this block. `Some` of those inputs, which then
    /// must stay quiet.
    fn quiet_routes(
        &self,
        graph: &CompiledDevelopmentGraph,
        inputs: &[[f32; MAX_BLOCK]],
        m: usize,
        ports: Ports,
        frames: usize,
    ) -> Option<Ports> {
        let mut needs = 0;
        for route in &graph.routes[m] {
            if ports & port_bit(route.to_port) == 0 {
                continue;
            }
            match route.source {
                Source::Input(i) => {
                    if inputs[i][..frames].iter().any(|&x| x != 0.0) {
                        return None;
                    }
                    needs |= 1 << i;
                }
                Source::Module { module, port } => {
                    if self.silent[module] & port_bit(port) == 0 {
                        return None;
                    }
                }
            }
        }
        Some(needs)
    }
}

/// The bit for port `port` in a mask; none past 63.
fn port_bit(port: usize) -> u64 {
    if port < 64 {
        1 << port
    } else {
        0
    }
}

/// Module `m`'s input bounds as the instance classes it: a route from a
/// silent output carries 0, one from an input of the instance the value it
/// holds (which then must hold), and one from another output what that
/// output declares.
struct Bounds<'a> {
    rest: &'a Resting,
    graph: &'a CompiledDevelopmentGraph,
    inputs: &'a [[f32; MAX_BLOCK]],
    m: usize,
    frames: usize,
    /// The instance's inputs a bound was read from.
    held: Cell<Ports>,
}

impl InputBounds for Bounds<'_> {
    fn bounds(&self, port: usize) -> Option<(f32, f32)> {
        let (mut low, mut high) = (0.0f32, 0.0f32);
        for route in &self.graph.routes[self.m] {
            if route.to_port != port {
                continue;
            }
            let (lo, hi) = match route.source {
                Source::Input(i) => {
                    self.held.set(self.held.get() | 1 << i);
                    let value = self.inputs[i][self.frames - 1];
                    (value, value)
                }
                Source::Module { module, port } => {
                    if self.rest.silent[module] & port_bit(port) != 0 {
                        (0.0, 0.0)
                    } else {
                        self.graph.modules[module].module().output_bounds(port)?
                    }
                }
            };
            low += lo;
            high += hi;
        }
        Some((low, high))
    }
}
