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
//! development, every definition it plays, down through those inside it
//! however declared (see [`Shape`]), and that holds the payload (a sample)
//! the document gives it, which a value following the document cannot
//! replace on the audio thread. The instance just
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
//! An instance playing voices keeps them so at the same count: each voice
//! keeps what it can of the voice it replaces, a `divisi` the change
//! touched carries on the notes it gave out, and the voices still ringing
//! out after a shrink ring on, following the document as the voices do,
//! unless the voices' definition changed: built from the old one, they
//! fade as the shrink fades a voice past its budget.
//!
//! An instance holding a module that writes controls, a sink or a beat
//! table rebuilds fresh, as before: those reach outside their module
//! through the instance's own directory, which a kept module would no
//! longer share.

use std::hash::{Hash, Hasher};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use super::super::control_surface::{AliasedControl, DevelopmentControlSurface};
use super::super::{DevelopmentFactory, DevelopmentModule};
use super::leaving::Leaving;
use super::{development, development_mut, next_token, voice};
use crate::control_request::{ControlIndex, DeclKind};
use crate::factory::{GraphModule, ModuleBuildResult};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::{ControlSurface, Invention, Module};

mod install;

/// What the surface of an instance knows of how it was built: its token,
/// the type and a fingerprint of each inner module, in module order, and a
/// fingerprint of its input and output ports.
#[derive(Clone)]
pub(in crate::invention::development) struct Shape {
    pub(super) token: u64,
    types: Box<[String]>,
    prints: Box<[u64]>,
    ports: u64,
    /// A fingerprint of what it plays: its definition and, through each
    /// nested development's own, every definition inside it, however it
    /// was declared.
    plays: u64,
}

/// The inner modules an instance takes over from the running instance
/// holding token `from`, as `(at, from)` pairs of indexes, its own first:
/// those it keeps (`moves`), and those of the same type it rebuilt, which
/// take over the ones they replace as they can (`takes`).
pub(super) struct Keep {
    from: u64,
    moves: Box<[(usize, usize)]>,
    takes: Box<[(usize, usize)]>,
    /// Whether the voices ringing out fade, built from a definition the
    /// change touched, rather than ring on in this instance.
    fades: bool,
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
    let prints: Box<[u64]> = (surface.order.ids.iter().enumerate())
        .map(|(at, id)| print(factory, surface, module.graph.modules.get(at), id))
        .collect();
    let definition = serde_json::to_string(&factory.definition).unwrap_or_default();
    let plays = hash(&(definition, &prints));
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
        plays,
    });
}

/// The fingerprint of inner module `id` in `factory`'s definition, built
/// as `module` with a surface among `surface`'s. A nested development is
/// fingerprinted by what it plays, as its own [`Shape`] says.
fn print(
    factory: &DevelopmentFactory,
    surface: &DevelopmentControlSurface,
    module: Option<&GraphModule>,
    id: &str,
) -> u64 {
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
    let plays = match module.and_then(|module| development(module.module())) {
        Some(_) => match shape_of(surface.surfaces.get(id)) {
            Some(shape) => Some(shape.plays),
            // Unmarked: nothing to compare it by, never kept.
            None => return next_token(),
        },
        None => None,
    };
    let config = serde_json::to_string(&spec.config).unwrap_or_default();
    hash(&(&spec.module_type, config, fed, inputs, plays))
}

/// The [`Shape`] of a nested development's `surface`, if it was marked.
fn shape_of(surface: Option<&ControlSurfaceInstance>) -> Option<&Shape> {
    let surface = surface?.as_any()?;
    surface
        .downcast_ref::<DevelopmentControlSurface>()?
        .shape
        .as_ref()
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The control thread's half of the one decision (see the module docs):
/// points `instance`, just built for a change planned to keep what it
/// leaves of the instance whose surface is `running`, and its `surface`,
/// at that instance. Returns whether it did; when it did not (see
/// [`keep_in`]), neither is touched and the change rebuilds the instance
/// fresh.
pub(crate) fn keep_over(
    instance: &mut GraphModule,
    surface: &mut Option<ControlSurfaceInstance>,
    running: &ControlSurfaceInstance,
) -> bool {
    let running = running
        .as_any()
        .and_then(|any| any.downcast_ref::<DevelopmentControlSurface>());
    let built = (surface.as_mut())
        .and_then(Arc::get_mut)
        .and_then(|surface| surface.as_any_mut())
        .and_then(|any| any.downcast_mut::<DevelopmentControlSurface>());
    match (development_mut(instance.module_mut()), built, running) {
        (Some(module), Some(built), Some(running)) => keep_in(module, built, running),
        _ => false,
    }
}

/// Points `module`, built with surface `built`, at the instance whose
/// surface is `running`: it keeps each inner module the change left as it
/// was, and a nested development the change touched keeps what it can of
/// the one it replaces, in turn. Refuses, touching nothing, when either is
/// unmarked, their ports differ, it holds a module reaching outside its
/// own, only one plays voices or they play a different number, or no
/// inner module pairs with one of the running instance's by id and type.
fn keep_in(
    module: &mut DevelopmentModule,
    built: &mut DevelopmentControlSurface,
    running: &DevelopmentControlSurface,
) -> bool {
    let reaches_out = |m: &GraphModule| {
        matches!(m, GraphModule::Sink(_))
            || !m.module().control_targets().is_empty()
            || m.module().beat_table().is_some()
    };
    if module.graph.modules.iter().any(reaches_out) {
        return false;
    }
    let voiced = match (&module.carry.voiced, &running.voiced) {
        (None, None) => None,
        (Some(mine), Some(theirs))
            if mine.count == theirs.count && mine.outputs == theirs.outputs =>
        {
            Some((mine.count, mine.outputs))
        }
        _ => return false,
    };
    let (Some(mine), Some(theirs)) = (&built.shape, &running.shape) else {
        return false;
    };
    if mine.ports != theirs.ports {
        return false;
    }
    let ids = &running.order.ids;
    let pairs: Vec<(usize, usize)> = (built.order.ids.iter().enumerate())
        .filter_map(|(at, id)| Some((at, ids.iter().position(|theirs| theirs == id)?)))
        .filter(|&(at, from)| mine.types.get(at) == theirs.types.get(from))
        .collect();
    // Kept as it is, a module plays on with the payloads it holds (a
    // sample written to it), which a value following the document cannot
    // replace on the audio thread: one holding another than the
    // document's is rebuilt.
    let same = |&(at, from): &(usize, usize)| {
        mine.prints.get(at) == theirs.prints.get(from)
            && !payload_differs(module, built, running, (at, from))
    };
    let moves: Box<[(usize, usize)]> = pairs.iter().copied().filter(same).collect();
    let takes: Box<[(usize, usize)]> = pairs.iter().copied().filter(|pair| !same(pair)).collect();
    let from = theirs.token;
    // The voices a definition edit touched keep what they can, each of
    // the voice it replaces; the voices ringing out, built from the old
    // definition, fade.
    for &(at, from) in takes.iter() {
        keep_nested(module, built, running, at, from);
    }
    if moves.is_empty() && takes.is_empty() {
        return false;
    }
    // The voices ringing out were built from the definition the running
    // voices play: they fade when the change touched it, or when they may
    // hold a sample the document no longer gives them (read before the
    // surface follows the voices it keeps). Voice 0's sample stands in for
    // theirs, which no surface reports: they differ only when a sample
    // write reached the voices but not those ringing out (accepted: rare,
    // and such a voice rings on with the sample it was given).
    let plays = |surface: &DevelopmentControlSurface| {
        let id = surface.order.ids.get(voice(0))?;
        shape_of(surface.surfaces.get(id)).map(|nested| nested.plays)
    };
    let fades = voiced.is_some()
        && (plays(built) != plays(running)
            || payload_differs(module, built, running, (voice(0), voice(0))));
    let kept: Vec<String> = (moves.iter())
        .map(|&(at, _)| built.order.ids[at].clone())
        .collect();
    built.follow(running, kept.into_iter());
    let waiting = Arc::new(AtomicBool::new(true));
    built.keeping = Some(waiting.clone());

    if let Some((count, outputs)) = voiced {
        module.carry.leaving = Leaving::new(&module.graph, count, outputs);
    }
    module.carry.keep = Some(Keep {
        from,
        moves,
        takes,
        fades,
        waiting,
    });
    true
}

/// Whether the inner module at `at` in `module`, built with surface
/// `built`, holds a payload (a sample) other than the one the module at
/// `from` in the running instance, whose surface is `running`, plays: as
/// its own surface says, or a name of the instance reaching it, through
/// which a write records it. One a name shares with other payloads, at
/// this level or in a development nested in it, counts as differing.
/// Read as the change is planned: a sample written in the moment between
/// the plan and the install is kept with the module, as the reply and the
/// surface then report it, until the next edit (accepted: rare, and heard
/// as written).
fn payload_differs(
    module: &DevelopmentModule,
    built: &DevelopmentControlSurface,
    running: &DevelopmentControlSurface,
    (at, from): (usize, usize),
) -> bool {
    let (Some(id), Some(theirs)) = (built.order.ids.get(at), running.order.ids.get(from)) else {
        return false;
    };
    let declared = module
        .graph
        .modules
        .get(at)
        .and_then(|m| m.module().declared());
    let Some((table, _)) = declared else {
        return false;
    };
    let payload = |key: &str| {
        let decl = table.resolve(key).and_then(|index| table.decl(index));
        decl.is_some_and(|(decl, _)| matches!(decl.kind, DeclKind::Payload))
    };
    let differs = |mine: &dyn ControlSurface, theirs: &dyn ControlSurface, key: &str| {
        mine.get_control(key).ok() != theirs.get_control(key).ok()
    };
    // A name reaching several payloads records one value for all: what
    // each holds cannot be told from it, so such a module is rebuilt.
    let shared = |name: &str| reaches_several(&running.controls, name);
    let named = (running.controls.iter())
        .filter(|alias| alias.module_id == *theirs && payload(&alias.key))
        .any(|alias| shared(&alias.meta.key) || differs(built, running, &alias.meta.key));
    let inner =
        (built.surfaces.get(id).zip(running.surfaces.get(theirs))).is_some_and(|(mine, theirs)| {
            (0..table.len()).any(|index| {
                let Some((decl, n)) = table.decl(ControlIndex(index as u16)) else {
                    return false;
                };
                let key = match decl.indexed {
                    true => format!("{}.{n}", decl.key),
                    false => decl.key.to_string(),
                };
                matches!(decl.kind, DeclKind::Payload) && differs(&**mine, &**theirs, &key)
            })
        });
    let nested = (module.graph.modules.get(at))
        .is_some_and(|m| fans_out(m.module(), built.surfaces.get(id)));
    named || inner || nested
}

/// Whether a name of the development `module`, whose surface is `surface`,
/// or of one nested in it, reaches several payloads: one value is recorded
/// for all, so what each holds cannot be told from it.
fn fans_out(module: &dyn Module, surface: Option<&ControlSurfaceInstance>) -> bool {
    let surface = surface
        .and_then(|surface| surface.as_any())
        .and_then(|surface| surface.downcast_ref::<DevelopmentControlSurface>());
    let (Some(inner), Some(surface), Some((table, _))) =
        (development(module), surface, module.declared())
    else {
        return false;
    };
    let shared = (0..table.len()).any(|index| {
        table
            .decl(ControlIndex(index as u16))
            .filter(|(decl, _)| matches!(decl.kind, DeclKind::Payload))
            .is_some_and(|(decl, _)| reaches_several(&surface.controls, &decl.key))
    });
    shared
        || (surface.order.ids.iter().zip(&inner.graph.modules))
            .any(|(id, nested)| fans_out(nested.module(), surface.surfaces.get(id)))
}

/// Whether the entries of the name `name` among `aliases` reach more than
/// one control: several entries for one control record its value alike.
fn reaches_several(aliases: &[AliasedControl], name: &str) -> bool {
    let mut targets = (aliases.iter())
        .filter(|alias| alias.meta.key == name)
        .map(|alias| (&alias.module_id, &alias.key));
    let first = targets.next();
    targets.any(|target| Some(target) != first)
}

/// Points the nested development at `at` in `module`, which the change
/// touched, at the one at `from` in the running instance: see [`keep_in`].
/// Its surface is shared with `built`'s directory, which lends it for the
/// call.
fn keep_nested(
    module: &mut DevelopmentModule,
    built: &mut DevelopmentControlSurface,
    running: &DevelopmentControlSurface,
    at: usize,
    from: usize,
) -> bool {
    let (Some(id), Some(theirs)) = (
        built.order.ids.get(at).cloned(),
        running.order.ids.get(from),
    ) else {
        return false;
    };
    let theirs = (running.surfaces.get(theirs))
        .and_then(|surface| surface.as_any())
        .and_then(|any| any.downcast_ref::<DevelopmentControlSurface>());
    let (Some(theirs), Some(nested)) = (
        theirs,
        development_mut(module.graph.modules[at].module_mut()),
    ) else {
        return false;
    };
    let directory = built.directory.clone();
    let mut directory = directory.lock().unwrap();
    let Some((index, key, lent)) = directory.shift_remove_full(&id) else {
        return false;
    };
    drop(lent);
    let mine = (built.surfaces.get_mut(&id))
        .and_then(Arc::get_mut)
        .and_then(|surface| surface.as_any_mut())
        .and_then(|any| any.downcast_mut::<DevelopmentControlSurface>());
    let kept = mine.is_some_and(|mine| keep_in(nested, mine, theirs));
    if let Some(surface) = built.surfaces.get(&id) {
        directory.shift_insert(index, key, surface.clone());
    }
    kept
}
