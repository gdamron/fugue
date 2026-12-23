//! Atomic topology publication: the audio thread's side.
//!
//! The control thread prepares a complete next topology as a [`Publication`]
//! (see `crate::invention::publish`) and submits it as an edit request, in
//! the queue control requests share. When the audio thread's request drain
//! reaches it, at the start of a block, it installs it in one step:
//! surviving instances move by key into the prepared module map (keeping
//! their phase and state), the derived structures are swapped in, each
//! survivor's feedback carry is copied across and only its inputs whose
//! connectivity changed are reset (see [`SurvivorRemap`]), and the boxed
//! publication, now holding the old map and old derived structures
//! (including removed and replaced instances), goes back to the control
//! thread on a bounded retire ring to be freed there. Installing never
//! allocates, frees, or locks, and no block ever plays part of a
//! publication.
//!
//! Queued input writes are plain `Copy` records resolved on the control
//! thread to module and port indices (see [`InputWrite`]), so applying one
//! never allocates, frees, or locks either.
//!
//! Writes and retirements travel on [`crate::spsc`] rings, whose
//! audio-side ends (a claimed [`Consumer`](crate::spsc::Consumer) for writes, the [`Producer`](crate::spsc::Producer) for
//! retirements) allocate, lock and wait for nothing, even while the
//! control-side peer is preempted mid-operation. (std's bounded channel can
//! spin or yield then.)

use indexmap::IndexMap;

use super::compile::CompiledTopology;
use super::notes::NoteTaps;
use super::{RoutingConnection, SignalGraph};
use crate::control_request::RampRoom;
use crate::invention::runtime::ModuleInstance;
use crate::{GraphModule, Module};

mod handover;
mod install;
mod landing;
mod link;
mod offline_landing;
mod remap;

pub(crate) use handover::Handover;
pub(crate) use landing::FateGuard;
#[cfg_attr(not(test), allow(unused_imports))]
pub(crate) use landing::{Fate, TIMED_EDIT_MODULE};
pub(super) use link::Disposition;
pub(crate) use link::{AudioLink, InputWrite, MAX_INPUT_PORT_NAME, MAX_INSTALLS_PER_BLOCK};
pub(crate) use remap::SurvivorRemap;

/// A complete next topology, prepared off the audio thread.
pub(crate) struct Publication {
    /// The next module map in final order. Prepared instances (new or
    /// replacement) are in place; each surviving module holds a vacant
    /// placeholder until the audio thread moves the running instance in.
    pub(crate) modules: IndexMap<String, ModuleInstance>,
    /// Whether each entry of `modules` (by index) is a survivor placeholder.
    pub(crate) survivor: Vec<bool>,
    /// Whether each entry of `modules` (by index) took over from the running
    /// instance it replaces (see [`Module::inherit`]). All false until the
    /// audio thread installs the publication; prepared at full length, so
    /// marking an entry never allocates.
    pub(crate) inherited: Vec<bool>,
    /// Whether each entry of `modules` (by index) was built to take over
    /// the running instance it replaces with the same controls (see
    /// `GraphChange::upsert_carried`): once it has (`inherited`), what was
    /// waiting for that instance goes on to it.
    pub(crate) carried: Vec<bool>,
    /// Whether each entry of `modules` (by index) was built to take over
    /// the inner modules of the running instance it replaces that its
    /// change left as they were (see `GraphChange::upsert_kept`): once it
    /// has (`inherited`), it keeps that instance's inputs, releases and
    /// onsets as a carried one does, so the notes it plays hold, but what
    /// was waiting for that instance is refused, as for any rebuild.
    pub(crate) keeps_notes: Vec<bool>,
    /// Sink module ids, in module order.
    pub(crate) sinks: Vec<String>,
    /// The string-keyed edge list the topology was compiled from.
    pub(crate) edges: Vec<RoutingConnection>,
    /// Derived structures, sized for the graph's block size.
    pub(crate) topology: CompiledTopology,
    /// Where each running module lands in `modules`, if it survives. Set by
    /// the publisher as it publishes (see [`Self::map_survivors`]).
    pub(crate) remap: SurvivorRemap,
    /// The publisher generation this publication creates. Set by the
    /// publisher as it publishes.
    pub(crate) generation: u64,
    /// Payloads for surviving modules, applied as it installs (see
    /// [`Handover`]). Set by the commit.
    pub(crate) handovers: Vec<Handover>,
    /// A timed edit's fate, which landing it decides (see `landing`); none
    /// for an immediate edit.
    pub(crate) fate: Option<FateGuard>,
    /// More room for the ramps of the tables the drain plays, when the
    /// graph it installs needs it (see [`RampRoom`]): taken as it installs,
    /// leaving here the room it replaces, freed with the rest.
    pub(crate) ramp_room: Option<RampRoom>,
    /// The note taps for the graph it installs, built from the same mirror;
    /// none for an offline edit, which reports no notes. Taken as it
    /// installs, leaving here the taps it replaces.
    pub(crate) note_taps: Option<NoteTaps>,
    /// The instance key of each module of the graph it installs, in module
    /// order, for the output taps (see `super::taps`); none for an offline
    /// edit. Taken as it installs, leaving here the keys it replaces.
    pub(crate) tap_keys: Option<Vec<u32>>,
}

impl Publication {
    /// Number of survivor placeholders the audio thread must fill.
    pub(crate) fn survivor_count(&self) -> usize {
        self.survivor.iter().filter(|&&s| s).count()
    }

    /// Maps the modules of the graph that will be running when this
    /// publication installs (`running`, ids in module order) onto this
    /// publication's survivors. Control thread only: allocates.
    pub(crate) fn map_survivors<'a>(&mut self, running: impl IntoIterator<Item = &'a str>) {
        self.remap = SurvivorRemap::map(running, &self.modules, &self.survivor);
    }
}

/// A port-less, state-less module holding a survivor's slot in a prepared
/// map. Zero-sized, so boxing and dropping it never touch the allocator.
struct Vacant;

impl Module for Vacant {
    fn name(&self) -> &str {
        "vacant"
    }

    fn process(&mut self, _frames: usize) -> bool {
        false
    }

    fn inputs(&self) -> &[&str] {
        &[]
    }

    fn outputs(&self) -> &[&str] {
        &[]
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        &mut []
    }

    fn output_block(&self, _index: usize) -> &[f32] {
        &[]
    }

    fn set_input(&mut self, _port: &str, _value: f32) -> Result<(), String> {
        Err(String::new())
    }

    fn get_output(&self, _port: &str) -> Result<f32, String> {
        Err(String::new())
    }
}

/// A placeholder for a surviving module in a prepared map.
pub(crate) fn vacant() -> ModuleInstance {
    GraphModule::Module(Box::new(Vacant))
}

#[cfg(test)]
mod tests;
