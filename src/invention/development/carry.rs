//! A development instance playing voices (`voice_count`) whose count an
//! edit changes takes over the voices still sounding.
//!
//! One decision, made on a control thread as the change is planned, drives
//! both halves: the change is to the count alone, of the instance now
//! running (see `crate::invention::reload::count_only`). The instance built
//! at the new count, all its voices fresh, is then pointed at the running
//! one ([`carry_over`]): its surface reads and writes the voices it will
//! take over through the running instance's surfaces of them, and the
//! instance holds the running one's token. As it installs, on the audio
//! thread, it takes over only the instance holding that token ([`Module::take_over`]);
//! nothing else is checked there, so the surface and the sound never
//! disagree. Any other rebuild starts fresh.
//!
//! The take-over swaps the voices `0..min(old, new)` with the running
//! instance's: the boxes change hands, so the voices sounding go on exactly
//! where they were, and the fresh ones they replace leave with the old
//! instance, to be freed on a control thread. The allocator and the summing
//! mixers carry on from the old ones (see `divisi`'s and the mixer's
//! `carry_voices_from`). The instance's values are copied into its cells,
//! and the voices it adds are given them, then join as voices that have
//! rested since the instance began: a note struck on one at once plays as
//! on a voice that had always been there. The voices a shrink drops ring
//! out in the instance that took over (see [`leaving`]).
//!
//! Any other edit that rebuilds an instance of the same type in place (a
//! definition edit, a config key no control takes) keeps the inner modules
//! it leaves as they were, by the same token and the same hook (see
//! [`keep`]).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::compiled_graph::Source;
use super::control_surface::DevelopmentControlSurface;
use super::rest::RestingScope;
use super::DevelopmentModule;
use crate::factory::{GraphModule, ModuleBuildResult};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::modules::divisi::Divisi;
use crate::modules::mixer::Mixer;
use crate::{Invention, Module, MAX_BLOCK};

mod keep;
mod leaving;

pub(crate) use keep::keep_over;
pub(super) use keep::{mark_inner, Shape};

/// How an instance plays voices and takes them over.
#[derive(Default)]
pub(crate) struct Carry {
    /// Names this instance, for the instance built to replace it (see
    /// [`mark_inner`]): zero until marked, and then never zero.
    token: u64,
    /// The inner modules it takes over as it installs, set on an instance
    /// built to keep another's (see [`keep`]).
    keep: Option<keep::Keep>,
    /// Set on an instance `voice_count` built (see [`mark_voiced`]).
    voiced: Option<Voiced>,
    /// Frames a voice added by a count change that could not join resting
    /// owes as rested, taken as it first rests.
    joined_late: u64,
    /// The voices a count change dropped, ringing out; set on an instance
    /// built to take another over (see [`carry_over`]).
    leaving: Option<leaving::Leaving>,
    /// It has processed a block since it was built.
    played: bool,
}

impl Carry {
    /// Whether a voice a count change dropped still rings in it.
    pub(super) fn rings(&self) -> bool {
        self.leaving.as_ref().is_some_and(leaving::Leaving::rings)
    }
}

/// What an instance playing voices is.
struct Voiced {
    /// How many voices it plays.
    count: usize,
    /// How many outputs each voice has, and so summing mixers it holds.
    outputs: usize,
    /// A fingerprint of the definition each voice plays.
    definition: u64,
    /// The token of the running instance whose voices this one takes over
    /// as it installs, set by [`carry_over`].
    from: Option<u64>,
}

/// What the surface of an instance playing voices knows of it: how many
/// voices it plays, how many outputs each has and a fingerprint of the
/// definition each plays.
#[derive(Clone, Copy)]
pub(super) struct VoicedSurface {
    count: usize,
    outputs: usize,
    definition: u64,
}

/// Inner module indexes in the instance `voices::wrapper` defines: the
/// allocator, then the voices, then a summing mixer per output.
const DIVISI: usize = 0;

fn voice(v: usize) -> usize {
    1 + v
}

fn sum(count: usize, o: usize) -> usize {
    1 + count + o
}

/// The id of each inner module, in order, of an instance playing `count`
/// voices with `outputs` outputs.
fn layout(count: usize, outputs: usize) -> impl Iterator<Item = String> {
    let voices = (0..count).map(|v| format!("voice{v}"));
    let sums = (0..outputs).map(|o| format!("sum{o}"));
    std::iter::once("div".to_string()).chain(voices).chain(sums)
}

/// The next token (see [`Carry`]).
fn next_token() -> u64 {
    static TOKENS: AtomicU64 = AtomicU64::new(1);
    TOKENS.fetch_add(1, Ordering::Relaxed)
}

/// Marks `built`, the instance `voices::build` made playing `count`
/// voices of `definition` with `outputs` outputs, so a count change can
/// take it over. Control thread. Leaves it unmarked, to be rebuilt fresh by
/// every change, if its inner modules are not laid out as expected, its
/// surface is shared or it holds no token.
pub(super) fn mark_voiced(
    built: &mut ModuleBuildResult,
    (count, outputs): (usize, usize),
    definition: &Invention,
) {
    let GraphModule::Module(module) = &mut built.module else {
        return;
    };
    let Some(module) = development_mut(module.as_mut()) else {
        return;
    };
    let Some(surface) = built.control_surface.as_mut().and_then(surface_mut) else {
        return;
    };
    if module.carry.token == 0 || !surface.order.ids.iter().cloned().eq(layout(count, outputs)) {
        return;
    }
    let definition = keep::fingerprint(definition);
    surface.voiced = Some(VoicedSurface {
        count,
        outputs,
        definition,
    });
    module.carry.voiced = Some(Voiced {
        count,
        outputs,
        definition,
        from: None,
    });
}

/// The control thread's half of the one decision (see the module docs):
/// points `instance`, just built for a change planned as a count-only
/// change of the instance whose surface is `running`, and its `surface`,
/// at that instance. Returns whether it did; when it did not (either was
/// not built playing voices, or the surface is already shared), neither
/// is touched and the change rebuilds the instance fresh.
pub(crate) fn carry_over(
    instance: &mut GraphModule,
    surface: &mut Option<ControlSurfaceInstance>,
    running: &ControlSurfaceInstance,
) -> bool {
    let Some((running, voiced, token)) =
        surface_of(running).and_then(|r| Some((r, r.voiced?, r.shape.as_ref()?.token)))
    else {
        return false;
    };
    let Some(module) = development_mut(instance.module_mut()) else {
        return false;
    };
    // Only voices playing the same definition move across, with the same
    // outputs (the audio thread checks those again): a definition changed
    // since the running instance was built rebuilds every voice.
    let alike =
        |mine: &&mut Voiced| mine.outputs == voiced.outputs && mine.definition == voiced.definition;
    let Some(mine) = module.carry.voiced.as_mut().filter(alike) else {
        return false;
    };
    let Some(built) = surface.as_mut().and_then(surface_mut) else {
        return false;
    };
    mine.from = Some(token);
    let (count, outputs) = (mine.count, mine.outputs);
    let kept = (0..count.min(voiced.count)).map(|v| format!("voice{v}"));
    built.follow(running, kept);
    module.carry.leaving = leaving::Leaving::new(&module.graph, count, outputs);
    if let (Some(built), Some(running)) = (&built.declared, &running.declared) {
        built.take_states_from(running);
    }
    true
}

impl DevelopmentControlSurface {
    /// Reads and writes its inner modules `kept` (by id) through
    /// `running`'s surfaces of them: the modules it will take over publish
    /// their values to their own cells, which those surfaces read. Control
    /// thread, before the change publishes, on a surface no one else holds
    /// yet, so its fixed copy of the directory is final before anyone
    /// reads it.
    fn follow(&mut self, running: &DevelopmentControlSurface, kept: impl Iterator<Item = String>) {
        let mut directory = self.directory.lock().unwrap();
        for id in kept {
            if let Some(surface) = running.surfaces.get(&id) {
                directory.insert(id.clone(), surface.clone());
                self.surfaces.insert(id, surface.clone());
            }
        }
    }
}

/// `module` as a development instance, to take voices from or give them to.
fn development_mut(module: &mut dyn Module) -> Option<&mut DevelopmentModule> {
    module.as_any_mut()?.downcast_mut::<DevelopmentModule>()
}

/// `module` as a development instance, to read.
fn development(module: &dyn Module) -> Option<&DevelopmentModule> {
    module.as_any()?.downcast_ref::<DevelopmentModule>()
}

/// `new` and `old`, each as the `T` it holds, for `new` to carry on from
/// `old`.
fn both<'a, T: 'static>(
    new: &'a mut GraphModule,
    old: &'a GraphModule,
) -> Option<(&'a mut T, &'a T)> {
    let new = new.module_mut().as_any_mut()?.downcast_mut()?;
    Some((new, old.module().as_any()?.downcast_ref()?))
}

/// `surface` as a development's, to read.
fn surface_of(surface: &ControlSurfaceInstance) -> Option<&DevelopmentControlSurface> {
    surface
        .as_any()?
        .downcast_ref::<DevelopmentControlSurface>()
}

/// `surface` as a development's, to change: only while no one else holds
/// it.
fn surface_mut(surface: &mut ControlSurfaceInstance) -> Option<&mut DevelopmentControlSurface> {
    let surface = Arc::get_mut(surface)?.as_any_mut()?;
    surface.downcast_mut::<DevelopmentControlSurface>()
}

impl DevelopmentModule {
    /// After a block it processed: a voice added by a count change that
    /// could not join resting has just rested, and owes what it missed.
    pub(super) fn owe_late_join(&mut self) {
        if self.rest.resting && self.carry.joined_late > 0 {
            self.rest
                .advance(std::mem::take(&mut self.carry.joined_late));
        }
    }

    /// The audio thread's half (see the module docs): takes over the
    /// voices of `previous` when it is the instance the change was planned
    /// against. Allocates, frees and locks nothing.
    pub(super) fn take_voices_from(&mut self, previous: &mut dyn Module) -> bool {
        let Some(previous) = development_mut(previous) else {
            return false;
        };
        let (Some(mine), Some(theirs)) = (&self.carry.voiced, &previous.carry.voiced) else {
            return false;
        };
        if mine.from != Some(previous.carry.token) || mine.outputs != theirs.outputs {
            return false;
        }
        let (count, outputs, old_count) = (mine.count, mine.outputs, theirs.count);
        let kept = count.min(old_count);
        previous.catch_up_to_leave();
        let (graph, old) = (&mut self.graph, &mut previous.graph);
        for v in 0..kept {
            graph.swap_module(voice(v), old, voice(v));
        }
        if let Some((new, old)) = both::<Divisi>(&mut graph.modules[DIVISI], &old.modules[DIVISI]) {
            new.carry_voices_from(old);
        }
        for o in 0..outputs {
            let at = sum(count, o);
            let old_sum = &old.modules[sum(old_count, o)];
            if let Some((new, old)) = both::<Mixer>(&mut graph.modules[at], old_sum) {
                new.carry_voices_from(old);
            }
            // The channels whose voices moved across play on rather than
            // fade: their sources are the same voices. A channel a fresh
            // voice now feeds keeps whatever departure it has.
            let sum = graph.modules[at].module_mut();
            for route in &graph.routes[at] {
                if let Source::Module { module, .. } = route.source {
                    if (voice(0)..voice(kept)).contains(&module) {
                        sum.set_input_connected(route.to_port, true);
                    }
                }
            }
        }
        self.take_leaving(previous, count, old_count);
        self.go_on_from(previous);
        self.seed_values(previous, kept);
        self.join_resting(kept, self.graph.current_sample);
        true
    }

    /// Before its modules are handed over: those of a resting instance have
    /// not moved on through its rest, so they catch up first, as for a
    /// write to it. Audio thread.
    fn catch_up_to_leave(&mut self) {
        if self.rest.resting {
            self.catch_up(MAX_BLOCK);
        }
    }

    /// Goes on from where `previous` stopped: at its frame, from the
    /// outputs it last gave. A value written to an input that stays
    /// unpatched holds across, a held gate included (the install keeps it,
    /// as for a survivor). Audio thread.
    fn go_on_from(&mut self, previous: &DevelopmentModule) {
        self.graph.current_sample = previous.graph.current_sample;
        self.output_buffers
            .copy_from_slice(&previous.output_buffers);
        if self.input_buffers.len() == previous.input_buffers.len() {
            self.input_buffers.copy_from_slice(&previous.input_buffers);
        }
    }

    /// Gives this instance `previous`'s values: copied into its cells, and
    /// written to its voices from `kept` on, built from the config rather
    /// than played. Audio thread.
    fn seed_values(&mut self, previous: &DevelopmentModule, kept: usize) {
        let (Some(controls), Some(theirs)) = (&self.controls, &previous.controls) else {
            return;
        };
        controls.seed_from(theirs, &mut self.graph.modules, voice(kept));
        // Each added voice holds its controls as a kept voice does, so
        // automation reaching them is held off alike.
        let count = self.carry.voiced.as_ref().map_or(0, |voiced| voiced.count);
        let modules = &self.graph.modules;
        let Some((_, kept_cells)) = (kept > 0)
            .then(|| modules[voice(0)].module().declared())
            .flatten()
        else {
            return;
        };
        for v in kept..count {
            if let Some((_, cells)) = modules[voice(v)].module().declared() {
                cells.holds.copy_from(&kept_cells.holds);
            }
        }
    }

    /// Lets the voices from `kept` on, just added, join as voices that have
    /// rested since the instance began `age` frames ago: each plays one
    /// silent frame to find it can rest, then owes the rest of its age as
    /// slept. Admitted against the callback's warm-up budget, with every
    /// other instance the callback admits, so voices added together never
    /// owe more than one budget; a voice the budget has no room for plays
    /// on, and owes its age once it first rests. Audio thread.
    fn join_resting(&mut self, kept: usize, age: u64) {
        let count = self.carry.voiced.as_ref().map_or(0, |voiced| voiced.count);
        let _resting = RestingScope::enter(true);
        for v in kept..count {
            let Some(voice) = development_mut(self.graph.modules[voice(v)].module_mut()) else {
                continue;
            };
            if age == 0 {
                continue;
            }
            voice.process(1);
            let owed = age - 1;
            match voice.rest.resting {
                true => voice.rest.advance(owed),
                false => voice.carry.joined_late = owed,
            }
        }
    }
}
