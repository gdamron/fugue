//! An edit that rebuilds a development instance in place keeps the inner
//! modules it leaves as they were, the way a reload keeps the top-level
//! modules it leaves as they were.
//!
//! The same one decision as a count change, made on a control thread as the
//! change is planned (see `crate::invention::reload::plan_reload`): the
//! instance is rebuilt in place, of the same type, by a reload, and the
//! change is not to the voice count alone. [`keep_over`] then pairs the
//! inner modules of the instance just built with those of the running one
//! by id, and keeps each whose fingerprint is the same: its type, its
//! config in the definition, what feeds it inside the instance and, for a
//! development, the definition it plays (see [`Shape`]). The instance just
//! built holds the running one's token and the pairs; as it installs, on
//! the audio thread, it takes over only the instance holding that token
//! (`Module::take_over`), swapping each kept module, its buffers and its
//! feedback carry in for the one it built. An inner module the change did
//! change is rebuilt as a top-level module is: one of the same type takes
//! over the one it replaces as it can (`Module::take_over`: a mixer glides
//! from the levels it was heard at), with its feedback carry and its
//! inputs connected again, and any other starts fresh.
//!
//! Values follow the document: a kept module is given the values the one
//! built in its place holds, those of the new config, and its holds are
//! cleared, as a fresh build's are. So the instance plays on with its notes
//! (the install keeps its inputs, see `Publication::keeps_notes`) but none
//! of the values written to it, and it is not reported carried.
//!
//! An instance holding a module that writes controls, a sink or a beat
//! table rebuilds fresh, as before: those reach outside their module
//! through the instance's own directory, which a kept module would no
//! longer share.

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::super::control_surface::DevelopmentControlSurface;
use super::super::{DevelopmentFactory, DevelopmentModule};
use super::{development_mut, next_token};
use crate::control_request::{apply_declared, holds_state, ControlIndex};
use crate::factory::{GraphModule, ModuleBuildResult};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::{Invention, Module, MAX_BLOCK};

/// What the surface of an instance knows of how it was built: its token,
/// the type and a fingerprint of each inner module, in module order, and a
/// fingerprint of its input and output ports.
#[derive(Clone)]
pub(in crate::invention::development) struct Shape {
    pub(super) token: u64,
    types: Box<[String]>,
    prints: Box<[u64]>,
    ports: u64,
}

/// The inner modules an instance takes over from the running instance
/// holding token `from`, as `(at, from)` pairs of indexes, its own first:
/// those it keeps (`moves`), and those of the same type it rebuilt, which
/// take over the ones they replace as they can (`takes`).
pub(super) struct Keep {
    from: u64,
    moves: Box<[(usize, usize)]>,
    takes: Box<[(usize, usize)]>,
    /// Shared with its surface, cleared once it has taken them over.
    waiting: Arc<AtomicBool>,
}

/// Marks `built`, an instance `factory` just built, with a token and its
/// [`Shape`], so an edit rebuilding it can keep what it leaves alone.
/// Control thread. Leaves it unmarked, to be rebuilt fresh by every edit,
/// when it is not a development instance or its surface is shared.
pub(in crate::invention::development) fn mark_inner(
    built: &mut ModuleBuildResult,
    factory: &DevelopmentFactory,
) {
    let GraphModule::Module(module) = &mut built.module else {
        return;
    };
    let Some(module) = development_mut(module.as_mut()) else {
        return;
    };
    let surface = (built.control_surface.as_mut())
        .and_then(Arc::get_mut)
        .and_then(|surface| surface.as_any_mut())
        .and_then(|any| any.downcast_mut::<DevelopmentControlSurface>());
    let Some(surface) = surface else {
        return;
    };
    let token = next_token();
    let prints = (surface.order.ids.iter())
        .map(|id| print(factory, id))
        .collect();
    let types = (surface.order.ids.iter())
        .map(|id| {
            let spec = factory
                .definition
                .modules
                .iter()
                .find(|spec| spec.id == *id);
            spec.map(|spec| spec.module_type.clone())
                .unwrap_or_default()
        })
        .collect();
    let ports = hash(&(&module.input_ports, &module.output_ports));
    module.carry.token = token;
    surface.shape = Some(Shape {
        token,
        types,
        prints,
        ports,
    });
}

/// The fingerprint of inner module `id` in `factory`'s definition.
fn print(factory: &DevelopmentFactory, id: &str) -> u64 {
    let definition: &Invention = &factory.definition;
    let Some(spec) = definition.modules.iter().find(|spec| spec.id == id) else {
        // Nothing to compare it by: never kept.
        return next_token();
    };
    let mut fed: Vec<(&str, Option<&str>, Option<&str>)> = (definition.connections.iter())
        .filter(|connection| connection.to == id)
        .map(|c| {
            (
                c.from.as_str(),
                c.from_port.as_deref(),
                c.to_port.as_deref(),
            )
        })
        .collect();
    fed.sort_unstable();
    let mut inputs: Vec<(&str, &str)> = (definition.inputs.iter())
        .filter(|input| input.to == id)
        .map(|input| (input.name.as_str(), input.to_port.as_str()))
        .collect();
    inputs.sort_unstable();
    let plays = (factory.registry.development(&spec.module_type))
        .map(|nested| serde_json::to_string(&nested.definition).unwrap_or_default());
    let config = serde_json::to_string(&spec.config).unwrap_or_default();
    hash(&(&spec.module_type, config, fed, inputs, plays))
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The control thread's half of the one decision (see the module docs):
/// points `instance`, just built for a change planned to keep what it
/// leaves of the instance whose surface is `running`, and its `surface`,
/// at that instance. Returns whether it did; when it did not (either is
/// not a development instance marked by its factory, either plays voices,
/// their ports differ, the instance holds a module reaching outside its
/// own, or no inner module is kept), neither is touched and the change
/// rebuilds the instance fresh.
pub(crate) fn keep_over(
    instance: &mut GraphModule,
    surface: &mut Option<ControlSurfaceInstance>,
    running: &ControlSurfaceInstance,
) -> bool {
    let running = running
        .as_any()
        .and_then(|any| any.downcast_ref::<DevelopmentControlSurface>());
    let Some((running, theirs)) = running.and_then(|r| Some((r, r.shape.as_ref()?))) else {
        return false;
    };
    let Some(module) = development_mut(instance.module_mut()) else {
        return false;
    };
    let reaches_out = |m: &GraphModule| {
        matches!(m, GraphModule::Sink(_))
            || !m.module().control_targets().is_empty()
            || m.module().beat_table().is_some()
    };
    let voiced = module.carry.voiced.is_some() || running.voiced.is_some();
    if voiced || module.graph.modules.iter().any(reaches_out) {
        return false;
    }
    let built = (surface.as_mut())
        .and_then(Arc::get_mut)
        .and_then(|surface| surface.as_any_mut())
        .and_then(|any| any.downcast_mut::<DevelopmentControlSurface>());
    let Some(built) = built else {
        return false;
    };
    let Some(mine) = built
        .shape
        .as_ref()
        .filter(|mine| mine.ports == theirs.ports)
    else {
        return false;
    };
    let ids = &running.order.ids;
    let pairs: Vec<(usize, usize)> = (built.order.ids.iter().enumerate())
        .filter_map(|(at, id)| Some((at, ids.iter().position(|theirs| theirs == id)?)))
        .filter(|&(at, from)| mine.types.get(at) == theirs.types.get(from))
        .collect();
    let same = |&(at, from): &(usize, usize)| mine.prints.get(at) == theirs.prints.get(from);
    let moves: Box<[(usize, usize)]> = pairs.iter().copied().filter(same).collect();
    let takes = pairs.iter().copied().filter(|pair| !same(pair)).collect();
    if moves.is_empty() {
        return false;
    }
    let kept: Vec<String> = (moves.iter())
        .map(|&(at, _)| built.order.ids[at].clone())
        .collect();
    built.follow(running, kept.into_iter());
    let waiting = Arc::new(AtomicBool::new(true));
    built.keeping = Some(waiting.clone());
    module.carry.keep = Some(Keep {
        from: theirs.token,
        moves,
        takes,
        waiting,
    });
    true
}

impl DevelopmentModule {
    /// The audio thread's half (see the module docs): takes over the inner
    /// modules the change left as they were from `previous` when it is the
    /// instance the change was planned against. Allocates, frees and locks
    /// nothing.
    pub(in crate::invention::development) fn keep_inner_from(
        &mut self,
        previous: &mut dyn Module,
    ) -> bool {
        let Some(previous) = development_mut(previous) else {
            return false;
        };
        let Some(keep) = &self.carry.keep else {
            return false;
        };
        if keep.from != previous.carry.token
            || self.input_buffers.len() != previous.input_buffers.len()
            || self.output_buffers.len() != previous.output_buffers.len()
        {
            return false;
        }
        // A resting instance's modules have not moved on through its rest:
        // they catch up first, as for a write to it.
        if previous.rest.resting {
            previous.catch_up(MAX_BLOCK);
        }
        let (graph, old) = (&mut self.graph, &mut previous.graph);
        for &(at, from) in keep.moves.iter() {
            std::mem::swap(&mut graph.modules[at], &mut old.modules[from]);
            std::mem::swap(&mut graph.out_bufs[at], &mut old.out_bufs[from]);
            std::mem::swap(&mut graph.out_prev[at], &mut old.out_prev[from]);
            let built = old.modules[from].module();
            follow_document(graph.modules[at].module_mut(), built);
        }
        for &(at, from) in keep.takes.iter() {
            let previous = old.modules[from].module_mut();
            if !graph.modules[at].module_mut().take_over(previous) {
                continue;
            }
            if graph.out_prev[at].len() == old.out_prev[from].len() {
                graph.out_prev[at].copy_from_slice(&old.out_prev[from]);
            }
            // It takes its sources for replaced (a mixer departs each
            // channel it heard): those still wired play on, as the outer
            // graph's install connects them again.
            let module = graph.modules[at].module_mut();
            for route in &graph.routes[at] {
                module.set_input_connected(route.to_port, true);
            }
        }
        self.graph.current_sample = previous.graph.current_sample;
        self.output_buffers
            .copy_from_slice(&previous.output_buffers);
        // A value written to an input that stays unpatched holds across, a
        // held gate included (the install keeps it, as for a survivor).
        self.input_buffers.copy_from_slice(&previous.input_buffers);
        keep.waiting.store(false, Ordering::Release);
        true
    }
}

/// Gives `kept`, an inner module taken over, the values `built`, the module
/// of the same type and config built in its place, holds: those of the
/// document. A value written to it since is replaced, gliding as any write
/// to it does, and its holds are cleared. An event fires nothing, and a
/// payload is left as it plays. Audio thread: allocation-, free- and
/// lock-free as long as `kept`'s `apply` is.
fn follow_document(kept: &mut dyn Module, built: &dyn Module) {
    let Some((_, theirs)) = built.declared() else {
        return;
    };
    for index in 0..theirs.len() {
        let control = ControlIndex(index as u16);
        let Some(value) = theirs.load(control) else {
            continue;
        };
        let differs = kept.declared().is_some_and(|(table, cells)| {
            holds_state(table, control) && cells.load(control) != Some(value)
        });
        if differs {
            let _ = apply_declared(kept, control, value);
        }
    }
    if let Some((_, cells)) = kept.declared() {
        cells.holds.copy_from(&theirs.holds);
    }
}
