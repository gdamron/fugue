//! The voices a count change drops ring out, as they would have.
//!
//! A shrink keeps voices `0..new` and drops the rest. A dropped voice that
//! may still sound (one that is not resting, or that holds a note) leaves
//! the pool but goes on playing in the instance that took over, in a
//! leaving slot: it gets the pitch, level and gate it held, the instance's
//! other inputs as every voice does, and the end of the note it holds, at
//! its frame (`divisi` finds it for that voice: see its `carry`). The
//! instance sums it into its outputs at the gain its channel was last heard
//! at, and its channel's departure is dropped, so it is not heard twice.
//! Writes to the instance's settings that reach every voice reach it too (an
//! event, a payload such as a sample to play, and automation, which lands in
//! the voices' own slots, do not). It gets no new notes, so once it rests it
//! is taken not to wake: from then on it costs one check a block, and the
//! instance may rest again. (An instance input that would have woken it, one
//! that silenced it mid-release and then let it sound, no longer reaches it:
//! every bundled instrument's only such input is its pedal, which cannot
//! sound a note that has ended.) It is freed with the instance, on a control
//! thread.
//!
//! A later change carries the voices still ringing on to the instance that
//! takes over, and leaves those that rest in the old one, freed with it. No
//! more than [`BUDGET`] voices leave at once: past it, the oldest whose note
//! has ended (then the oldest) fades out as a mixer channel an edit removes
//! does. A voice that never rests (see `rest`), or holds a development that
//! never does, and any voice of a change that rebuilds fresh, fades at the
//! change.
//!
//! The slots, the placeholders they hold and what they record are sized to
//! the budget on the control thread as the change is prepared (it knows
//! the running instance's count, but not how many voices it still has
//! leaving); the audio thread only swaps boxes into and out of them.

use super::super::compiled_graph::{CompiledDevelopmentGraph, Source};
use super::super::rest::warming;
use super::super::DevelopmentModule;
use super::room::Room;
use super::{development, sum, voice, DIVISI};
use crate::control_request::{apply_declared, take_automation, ControlIndex, RtValue};
use crate::factory::GraphModule;
use crate::invention::graph::vacant;
use crate::modules::divisi::{Divisi, MAX_VOICES};
use crate::modules::mixer::{Heard, Mixer};
use crate::Module;

/// The most voices an instance has leaving at once.
pub(crate) const BUDGET: usize = MAX_VOICES;

/// An instance's leaving slots.
pub(in crate::invention::development) struct Leaving {
    slots: Vec<Slot>,
    /// Slots holding a voice: `..awake` still ring, oldest first, and
    /// `awake..held` rest.
    held: usize,
    awake: usize,
    /// What reaches each voice input, as voice 0 of this instance is fed.
    feeds: Box<[(usize, Feed)]>,
    /// Each output's port on a voice.
    ports: Box<[usize]>,
    /// The instance's voice count.
    count: usize,
    /// Its voices `..heard` have played into a block: in an instance it
    /// took them over from. Until it plays, the others, which a grow
    /// added, have sounded nothing.
    heard: usize,
}

/// What feeds one input of a leaving voice.
#[derive(Clone, Copy)]
enum Feed {
    Frequency,
    Gate,
    Velocity,
    /// The instance's input, which reaches every voice.
    Input(usize),
}

struct Slot {
    /// The voice, or a placeholder.
    voice: GraphModule,
    frequency: f32,
    velocity: f32,
    gate: f32,
    /// Holds a note still to end: the last one, whose end is the next
    /// gate-off, or with `note_off` wired any, whose end that names.
    holds: bool,
    /// The note it holds is the latest struck.
    latest: bool,
    /// Per output: its channel's left gain as last heard, and the master.
    gains: Box<[(f32, f32)]>,
    /// Per output: what was last heard of it, to fade from.
    heard: Box<[Heard]>,
    /// The sum channel it was heard on, while no instance has played a
    /// block since it left: a departure for it may still wait.
    channel: Option<usize>,
}

impl Leaving {
    /// Leaving slots for an instance whose inner graph is `graph`, playing
    /// `count` voices with `outputs` outputs; `None` if voice 0 is not fed
    /// and summed as the wrapper does, and nothing then rings out. Control
    /// thread: allocates. `None` too when its voices can never rest, down
    /// through the developments inside them: those fade at a shrink.
    pub(super) fn new(
        graph: &CompiledDevelopmentGraph,
        count: usize,
        outputs: usize,
    ) -> Option<Self> {
        if graph
            .modules
            .get(voice(0))
            .is_none_or(|v| never_rests(v.module()))
        {
            return None;
        }
        let feeds = graph.routes[voice(0)]
            .iter()
            .map(|route| {
                let feed = match route.source {
                    Source::Input(input) => Feed::Input(input),
                    Source::Module { module, port } if module == DIVISI => match port / count {
                        0 => Feed::Frequency,
                        1 => Feed::Gate,
                        _ => Feed::Velocity,
                    },
                    Source::Module { .. } => return None,
                };
                Some((route.to_port, feed))
            })
            .collect::<Option<Box<[_]>>>()?;
        let ports = (0..outputs)
            .map(|o| {
                graph.routes[sum(count, o)]
                    .iter()
                    .find_map(|route| match route.source {
                        Source::Module { module, port } if module == voice(0) => Some(port),
                        _ => None,
                    })
            })
            .collect::<Option<Box<[_]>>>()?;
        let slots = (0..BUDGET)
            .map(|_| Slot {
                voice: vacant(),
                frequency: 0.0,
                velocity: 0.0,
                gate: 0.0,
                holds: false,
                latest: false,
                gains: vec![(0.0, 0.0); outputs].into_boxed_slice(),
                heard: vec![Heard::default(); outputs].into_boxed_slice(),
                channel: None,
            })
            .collect();
        Some(Self {
            slots,
            held: 0,
            awake: 0,
            feeds,
            ports,
            count,
            heard: 0,
        })
    }

    /// How many voices ring out, and how many it holds (resting ones too).
    #[cfg(test)]
    fn counts(&self) -> (usize, usize) {
        (self.awake, self.held)
    }

    /// Each voice it holds leaving, ringing or rested.
    pub(super) fn held_voices(&mut self) -> impl Iterator<Item = &mut GraphModule> {
        self.slots[..self.held]
            .iter_mut()
            .map(|slot| &mut slot.voice)
    }

    /// Whether a leaving voice still rings.
    pub(in crate::invention::development) fn rings(&self) -> bool {
        self.awake > 0
    }
}

impl DevelopmentModule {
    /// Takes the voices leaving `previous` that may still sound, as this
    /// instance takes it over at `count` voices from `old_count`: those
    /// it had leaving still ringing, oldest first, then its voices
    /// `count..old_count`. Past the budget some fade out (see the module
    /// docs). Audio thread, after the summing mixers took over: allocates,
    /// frees and locks nothing.
    pub(super) fn take_leaving(
        &mut self,
        previous: &mut DevelopmentModule,
        count: usize,
        old_count: usize,
    ) {
        let Some(mine) = self.carry.leaving.as_mut() else {
            return;
        };
        mine.held = 0;
        let (graph, old) = (&mut self.graph, &mut previous.graph);
        // Which of the old voices have played into a block: not one a grow
        // added since, or one of an instance that never played, even if a
        // write has woken it.
        let played = previous.carry.played;
        let heard = match (played, previous.carry.leaving.as_ref()) {
            (true, _) => old_count,
            (false, theirs) => theirs.map_or(0, |theirs| theirs.heard.min(old_count)),
        };
        mine.heard = heard.min(count);
        // A voice rings out if it may still sound; whether it holds a note.
        let mut dropped = [None; BUDGET];
        if let Some(old_divisi) = divisi(old) {
            let leaves = dropped.iter_mut().enumerate();
            for (v, rings) in leaves.take(heard).skip(count) {
                let holds = old_divisi.holds_note(v);
                *rings = development(old.modules[voice(v)].module())
                    .filter(|voice| holds || !voice.rest.resting)
                    .map(|_| holds);
            }
        }
        let theirs = previous.carry.leaving.as_mut();
        let slots = (theirs.iter()).flat_map(|theirs| &theirs.slots[..theirs.awake]);
        let holding = slots.map(|slot| slot.holds);
        let mut room = Room::of(BUDGET, holding.chain(dropped.into_iter().flatten()));
        if let Some(theirs) = theirs {
            for slot in &mut theirs.slots[..theirs.awake] {
                // Heard on a channel whose departure still waits: the
                // channel's own departure fades it, or is dropped here.
                let channel = slot.channel.filter(|_| !played);
                if room.lacks(slot.holds) {
                    if channel.is_none() {
                        fade(graph, count, slot);
                    }
                    continue;
                }
                let into = &mut mine.slots[mine.held];
                std::mem::swap(&mut into.voice, &mut slot.voice);
                into.frequency = slot.frequency;
                into.velocity = slot.velocity;
                into.gate = slot.gate;
                into.holds = slot.holds;
                into.latest = slot.latest;
                into.gains.copy_from_slice(&slot.gains);
                into.heard.copy_from_slice(&slot.heard);
                into.channel = channel;
                if let Some(ch) = channel {
                    keep_heard(graph, count, ch);
                }
                mine.held += 1;
            }
        }
        for (v, holds) in dropped.into_iter().enumerate() {
            let Some(holds) = holds.filter(|&holds| !room.lacks(holds)) else {
                continue;
            };
            let into = &mut mine.slots[mine.held];
            if let Some(old_divisi) = divisi(old) {
                (into.frequency, into.velocity, into.gate) = old_divisi.latched(v);
                into.holds = holds;
                into.latest = old_divisi.holds_last_note(v);
            }
            for (o, (gains, heard)) in into.gains.iter_mut().zip(&mut into.heard).enumerate() {
                let sum = old.modules[sum(old_count, o)].module().as_any();
                if let Some(old_sum) = sum.and_then(|any| any.downcast_ref::<Mixer>()) {
                    *gains = old_sum.heard_left(v);
                    *heard = old_sum.channel_heard(v);
                }
            }
            std::mem::swap(&mut into.voice, &mut old.modules[voice(v)]);
            into.channel = Some(v);
            keep_heard(graph, count, v);
            mine.held += 1;
        }
        mine.awake = mine.held;
    }

    /// Fades every voice `previous` had leaving, built from a definition the
    /// change touched, through the summing mixers this instance at `count`
    /// voices kept from it, as a voice past the budget fades: once. A voice
    /// heard on a channel whose departure the shrink dropped for it, and
    /// which no block has played since, takes that departure's place, so a
    /// later change carrying the mixers on cannot play it as well. Its own
    /// slots, when it has any, hold none, and know which of its voices
    /// have played, as [`take_leaving`](Self::take_leaving)'s do. Audio
    /// thread: allocates, frees and locks nothing.
    pub(super) fn fade_leaving(&mut self, previous: &mut DevelopmentModule, count: usize) {
        let played = previous.carry.played;
        let theirs = previous.carry.leaving.as_ref();
        if let Some(mine) = self.carry.leaving.as_mut() {
            let heard = match played {
                true => count,
                false => theirs.map_or(0, |theirs| theirs.heard.min(count)),
            };
            (mine.held, mine.awake, mine.heard) = (0, 0, heard);
        }
        let Some(theirs) = theirs else {
            return;
        };
        for slot in &theirs.slots[..theirs.awake] {
            if let Some(ch) = slot.channel.filter(|_| !played) {
                for (_, mixer) in sums(&mut self.graph, count) {
                    mixer.forget_heard(ch);
                }
            }
            fade(&mut self.graph, count, slot);
        }
    }

    /// Plays the voices still ringing out over `frames` frames, after the
    /// inner graph has (so `divisi` has seen this block's gate), summed
    /// into the outputs. One that rests, holding no note, stops ringing.
    /// Audio thread: allocates, frees and locks nothing.
    pub(in crate::invention::development) fn ring_leaving(&mut self, frames: usize) {
        self.carry.played |= frames > 0;
        let Some(leaving) = self.carry.leaving.as_mut() else {
            return;
        };
        if leaving.awake == 0 || frames == 0 {
            return;
        }
        let divisi = divisi(&self.graph);
        let released = divisi.and_then(Divisi::away_released);
        let by_note = divisi.filter(|divisi| divisi.ends_by_note());
        let warming = warming();
        let mut s = 0;
        while s < leaving.awake {
            let slot = &mut leaving.slots[s];
            let ended = match by_note {
                _ if !slot.holds => None,
                Some(divisi) => divisi.left_ended(slot.frequency, &mut slot.latest, frames),
                None => released,
            };
            let voice = slot.voice.module_mut();
            for &(port, feed) in leaving.feeds.iter() {
                let into = &mut voice.input_block_mut(port)[..frames];
                match feed {
                    Feed::Frequency => into.fill(slot.frequency),
                    Feed::Velocity => into.fill(slot.velocity),
                    Feed::Gate => {
                        into.fill(slot.gate);
                        if let Some(at) = ended {
                            into[at.min(frames)..].fill(0.0);
                        }
                    }
                    Feed::Input(input) => {
                        into.copy_from_slice(&self.input_buffers[input][..frames])
                    }
                }
            }
            if !warming {
                take_automation(voice);
            }
            voice.process(frames);
            for (o, &port) in leaving.ports.iter().enumerate() {
                let (gain, master) = slot.gains[o];
                let block = &voice.output_block(port)[..frames];
                for (out, x) in self.output_buffers[o][..frames].iter_mut().zip(block) {
                    *out += x * gain * master;
                }
                slot.heard[o] = slot.heard[o].after(block);
            }
            if ended.is_some() {
                slot.holds = false;
                slot.gate = 0.0;
            }
            let rests = development(voice).is_some_and(|voice| voice.rest.resting);
            if rests && !slot.holds {
                leaving.slots[s..leaving.awake].rotate_left(1);
                leaving.awake -= 1;
            } else {
                s += 1;
            }
        }
    }

    /// Hands a write of `control` reaching every voice of the pool to the
    /// voices still ringing, as the pool they left would have taken it.
    /// Audio thread: allocation-, free- and lock-free as long as the
    /// voices' `apply` are.
    pub(in crate::invention::development) fn write_leaving(
        &mut self,
        control: ControlIndex,
        value: RtValue,
    ) {
        let (Some(controls), Some(leaving)) = (&self.controls, self.carry.leaving.as_mut()) else {
            return;
        };
        let (awake, count) = (leaving.awake, leaving.count);
        if awake == 0 {
            return;
        }
        let slots = &mut leaving.slots[..awake];
        controls.for_each_voice_alias(control, value, voice(0)..voice(count), |index, value| {
            for slot in slots.iter_mut() {
                let _ = apply_declared(slot.voice.module_mut(), index, value);
            }
        });
    }

    /// Ends the events the voices still ringing took this block.
    pub(in crate::invention::development) fn finish_leaving_events(&mut self) {
        if let Some(leaving) = &mut self.carry.leaving {
            for slot in &mut leaving.slots[..leaving.awake] {
                slot.voice.module_mut().finish_events();
            }
        }
    }

    /// What the voices still ringing out add to the instance's counts:
    /// development instances, and those resting (see
    /// [`Module::development_instances`]). One that has come to rest is
    /// not counted. Audio thread: allocation-, free- and lock-free.
    pub(in crate::invention::development) fn leaving_instances(&self) -> (usize, usize) {
        let Some(leaving) = &self.carry.leaving else {
            return (0, 0);
        };
        let ringing = leaving.slots[..leaving.awake]
            .iter()
            .map(|slot| slot.voice.module());
        ringing.fold((0, 0), |(instances, resting), voice| {
            (
                instances + voice.development_instances(),
                resting + voice.resting_instances(),
            )
        })
    }

    /// The tails every voice it holds leaving retired, ringing or rested:
    /// a voice that moves on to another instance takes its count with it,
    /// and one left behind is counted as the instance goes. Audio thread.
    pub(in crate::invention::development) fn leaving_tails_retired(&self) -> u64 {
        let held = self
            .carry
            .leaving
            .iter()
            .flat_map(|leaving| &leaving.slots[..leaving.held]);
        held.map(|slot| slot.voice.module().tails_retired()).sum()
    }

    /// How many voices this instance has leaving that still ring, and how
    /// many it holds, resting ones included.
    #[cfg(test)]
    pub(crate) fn leaving_voices(&self) -> (usize, usize) {
        self.carry.leaving.as_ref().map_or((0, 0), Leaving::counts)
    }
}

/// Whether `module` can never rest by its definition, or holds a
/// development, at any depth, that can never (see `rest`).
fn never_rests(module: &dyn Module) -> bool {
    development(module).is_some_and(|inner| {
        inner.rest.never() || (inner.graph.modules.iter()).any(|m| never_rests(m.module()))
    })
}

/// The `divisi` giving out an instance's notes.
fn divisi(graph: &CompiledDevelopmentGraph) -> Option<&Divisi> {
    graph.modules[DIVISI]
        .module()
        .as_any()?
        .downcast_ref::<Divisi>()
}

/// The summing mixers of an instance playing `count` voices, each with
/// its output's index.
fn sums(
    graph: &mut CompiledDevelopmentGraph,
    count: usize,
) -> impl Iterator<Item = (usize, &mut Mixer)> + '_ {
    (graph.modules[sum(count, 0)..].iter_mut())
        .enumerate()
        .filter_map(|(o, module)| {
            let mixer = module.module_mut().as_any_mut()?.downcast_mut::<Mixer>()?;
            Some((o, mixer))
        })
}

/// Channel `ch` of the summing mixers rings out instead of departing.
fn keep_heard(graph: &mut CompiledDevelopmentGraph, count: usize, ch: usize) {
    for (_, mixer) in sums(graph, count) {
        mixer.keep_heard(ch);
    }
}

/// The voice in `slot` stops ringing: it leaves through the summing mixers
/// as a removed channel does, from what was last heard of it.
fn fade(graph: &mut CompiledDevelopmentGraph, count: usize, slot: &Slot) {
    for (o, mixer) in sums(graph, count) {
        let (Some(&heard), Some(&(gain, _))) = (slot.heard.get(o), slot.gains.get(o)) else {
            continue;
        };
        mixer.depart_voice(heard, gain);
    }
}
