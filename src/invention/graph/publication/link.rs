//! The audio thread's end of a live graph's link to its publisher: taking
//! edits and input writes off their queues, and handing back what each
//! edit retired.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::Publication;
use crate::invention::graph::SignalGraph;
use crate::spsc::{Consumer, Producer};

/// Longest input port name a queued write can target. Applying a write
/// copies the port's name into a stack buffer of this size (see
/// [`SignalGraph::apply_input`]); the control side refuses longer names.
pub(crate) const MAX_INPUT_PORT_NAME: usize = 128;

/// A direct write to a module's input port, delivered at the next block.
///
/// Resolved on the control thread, under the publisher lock, against the
/// publisher's mirror as of `generation`: `module_idx` is the module's
/// position in that mirror, which is the audio graph's module order once
/// that generation is installed, and `port_idx` its position in the
/// module's inputs. Plain data, so receiving and applying one never
/// allocates or frees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InputWrite {
    pub(crate) generation: u64,
    pub(crate) module_idx: usize,
    pub(crate) port_idx: usize,
    pub(crate) value: f32,
}

/// What the audio thread does with a queued write or request this block.
pub(in crate::invention::graph) enum Disposition {
    /// Apply it at this module index of the running graph.
    Apply(usize),
    /// Keep it: it targets a publication not yet installed.
    Hold,
    /// Drop it: its target went away, or its order can no longer be mapped.
    Drop,
}

/// Edits the audio thread installs in one block at most. Edits queue one
/// per change and the reclaimer frees retirements on a short cadence, so a
/// block rarely meets more than one; this only bounds the block's work.
pub(crate) const MAX_INSTALLS_PER_BLOCK: usize = 8;

/// The audio thread's end of a live graph's link to the control thread.
///
/// It tracks the generation of the installed publication, so each queued
/// input write (tagged with the generation it was resolved against) is
/// applied to the right instance:
///
/// - tagged with the installed generation: applied at its index;
/// - tagged with the generation an install just replaced: mapped into the
///   new order through its survivor remap, and dropped when its module was
///   removed or rebuilt (its target went away);
/// - tagged with a newer generation: its publication is published but not
///   yet installed (a retirement is held, say), so it waits in a fixed,
///   preallocated ring and is applied right after that install. When the
///   ring is full the queue is left undrained, so the control side sees
///   [`crate::invention::runtime::GraphCommandError::QueueFull`] rather than
///   a write being lost;
/// - anything else: dropped. The publisher's generations are consecutive
///   and the writes are mapped through every install, so this is only a
///   defensive fallback.
pub(crate) struct AudioLink {
    pub(super) inputs: Consumer<InputWrite>,
    pub(super) retire: Producer<Box<Publication>>,
    /// A retirement the retire ring had no room for. While it is held no
    /// further edit is installed, so the audio thread never holds more
    /// than this one; it is sent as soon as the ring has room.
    pub(super) held: Option<Box<Publication>>,
    /// Publications installed so far, for observation off the audio thread.
    /// The publisher holds the other reference, and reads its count to tell
    /// whether this side still exists.
    pub(super) applied: Arc<AtomicU64>,
    /// The generation of the installed publication; the publisher starts
    /// at 0 with the graph it linked.
    pub(super) installed: u64,
    /// Writes for a publication not yet installed, oldest first. Allocated
    /// once at link time and never pushed past its capacity.
    pub(super) pending: Vec<InputWrite>,
    /// A timed edit taken at this segment start, to install there.
    pub(super) landed: Option<Box<Publication>>,
    /// The publication a timed edit's landing retired, kept to map what
    /// was submitted against the generation it replaced (see `landing`).
    pub(super) bridge: Option<Box<Publication>>,
}

impl AudioLink {
    /// Links a graph to its publisher. `inputs` is the claimed consumer of
    /// a ring of `input_capacity` writes; the ring for writes awaiting a
    /// publication is allocated here at the same size. `retire` hands
    /// retired publications to the control thread. Publications themselves
    /// arrive as edits in the graph's request queue.
    pub(crate) fn new(
        inputs: Consumer<InputWrite>,
        input_capacity: usize,
        retire: Producer<Box<Publication>>,
        applied: Arc<AtomicU64>,
    ) -> Self {
        Self {
            inputs,
            retire,
            held: None,
            applied,
            installed: 0,
            pending: Vec::with_capacity(input_capacity.max(1)),
            landed: None,
            bridge: None,
        }
    }

    /// Sends a held retirement if there is room; true when none is held.
    pub(super) fn flush_held(&mut self) -> bool {
        match self.held.take() {
            None => true,
            Some(retired) => {
                self.retire(retired);
                self.held.is_none()
            }
        }
    }

    /// Hands a publication back to the control thread, holding it when the
    /// ring is full rather than freeing it.
    pub(super) fn retire(&mut self, retired: Box<Publication>) {
        if let Err(retired) = self.retire.push(retired) {
            self.held = Some(retired);
        }
    }
}

impl SignalGraph {
    /// Drains the request queue, which installs every edit it reaches in
    /// queue order, and applies queued input writes (see [`AudioLink`] for
    /// which instance each write reaches): through each install, with its
    /// retired publication in hand, then once more for writes to the graph
    /// as installed. Writes are applied after an install, so its input
    /// reset never clears one, and before the retired publication goes
    /// back, so its remaps are in hand. A written port that stays
    /// unconnected keeps its value through later installs too, including
    /// one that falls back to recompiling (which `ensure_process_order`
    /// runs afterwards; see [`SignalGraph::recompile`]).
    ///
    /// A timed edit's bridge (see `landing`) goes back first, once the
    /// publisher has adopted its edit and nothing is left to map through
    /// it; until then no further edit installs, nor while it waits for
    /// room to go back.
    ///
    /// An edit installs only while no retirement is held, so the audio
    /// thread never holds more than one, and at most
    /// [`MAX_INSTALLS_PER_BLOCK`] install per block, however fast the
    /// reclaimer makes room; the queue behind them waits.
    /// Allocation-, free-, and lock-free; runs at the start of a block.
    pub(in crate::invention::graph) fn drain_link(&mut self) {
        self.with_link(Self::drain_link_with);
    }

    /// [`Self::drain_link`] with the link taken out of the graph, and each
    /// edit's publication held `in_hand` from its pop until it retires (or
    /// the bridge, while writes map through it).
    fn drain_link_with(&mut self, link: &mut AudioLink, in_hand: &mut Option<Box<Publication>>) {
        let mut budget = self.requests.as_ref().map_or(0, |drain| drain.pop_limit);
        let mut installs = 0;
        // Read before anything is drained (see `landing`).
        let adopted = link.bridge.is_some()
            && self
                .requests
                .as_ref()
                .is_some_and(|drain| drain.adopted(link.installed));
        loop {
            // A bridge goes before the next edit installs, so the link
            // never holds two publications back.
            let can_install =
                installs < MAX_INSTALLS_PER_BLOCK && link.bridge.is_none() && link.flush_held();
            let drained =
                self.drain_requests(link.installed, can_install, &mut budget, link.bridge());
            let Some(publication) = drained else {
                if self.release_bridge(link, in_hand, adopted) {
                    continue;
                }
                break;
            };
            let publication = in_hand.insert(publication);
            let previous = self.install_linked(link, publication);
            self.drain_inputs(link, Some((previous, publication)));
            if let Some(publication) = in_hand.take() {
                link.retire(publication);
            }
            installs += 1;
        }
        // In hand, as the edits are, while the writes apply.
        *in_hand = link.bridge.take();
        let retired = in_hand
            .as_deref()
            .map(|bridge| (bridge.generation - 1, bridge));
        self.drain_inputs(link, retired);
        link.bridge = in_hand.take();
    }

    /// Installs `publication`, counts it, and maps the requests waiting for
    /// the generation it replaced, which it returns.
    pub(super) fn install_linked(
        &mut self,
        link: &mut AudioLink,
        publication: &mut Publication,
    ) -> u64 {
        self.install(publication);
        let previous = std::mem::replace(&mut link.installed, publication.generation);
        link.applied.fetch_add(1, Ordering::Relaxed);
        self.remap_requests(link.installed, Some((previous, publication)));
        previous
    }

    /// Applies queued input writes for the installed generation, maps those
    /// for the one `retired` replaced, and holds those for a newer one.
    /// Takes at most the ring's capacity from the queue per call, so a
    /// sender keeping pace cannot hold the block here. Returns whether
    /// nothing for the installed generation or an older one is left in the
    /// queue: it emptied, or holds a write for a newer one, so everything
    /// behind it is newer too.
    pub(super) fn drain_inputs(
        &mut self,
        link: &mut AudioLink,
        retired: Option<(u64, &Publication)>,
    ) -> bool {
        let installed = link.installed;
        // Held writes came off the queue first, so they go first.
        link.pending.retain(|write| {
            match self.dispose(write.generation, write.module_idx, installed, retired, true) {
                Disposition::Apply(module_idx) => {
                    self.apply_input(module_idx, write.port_idx, write.value);
                    false
                }
                Disposition::Hold => true,
                Disposition::Drop => false,
            }
        });
        // A full ring leaves the rest in the queue: every write behind a
        // held one is at least as new, so it would be held too.
        let limit = link.pending.capacity();
        for _ in 0..limit {
            if link.pending.len() == limit {
                return true;
            }
            let Some(write) = link.inputs.pop() else {
                return true;
            };
            match self.dispose(write.generation, write.module_idx, installed, retired, true) {
                Disposition::Apply(module_idx) => {
                    self.apply_input(module_idx, write.port_idx, write.value)
                }
                Disposition::Hold => link.pending.push(write),
                Disposition::Drop => {}
            }
        }
        !link.pending.is_empty()
    }

    /// Decides where a write or request resolved against module `old` of
    /// `generation` goes, given the installed generation and, in a block
    /// that installed, the generation installed before it with the retired
    /// publication (whose remap maps from that generation's order). One
    /// for a module rebuilt taking over its running instance goes on to
    /// the new instance, once it has taken over, when it `follows_carry`:
    /// a payload prepared for the instance's old shape (a sample fanned out
    /// to each voice) does not, and is refused as for a module rebuilt.
    pub(in crate::invention::graph) fn dispose(
        &self,
        generation: u64,
        old: usize,
        installed: u64,
        retired: Option<(u64, &Publication)>,
        follows_carry: bool,
    ) -> Disposition {
        if generation == installed {
            return Disposition::Apply(old);
        }
        if generation > installed {
            return Disposition::Hold;
        }
        let Some((previous, retired)) = retired else {
            return Disposition::Drop;
        };
        if generation != previous {
            return Disposition::Drop;
        }
        // The retired map is the previous generation's order.
        let old_id = retired.modules.get_index(old).map(|(id, _)| id);
        let target = retired.remap.get(old).map(|new| (old_id, new));
        // The same defensive id check as `carry_survivors`.
        match target {
            Some((Some(old_id), new))
                if self
                    .modules
                    .get_index(new)
                    .is_some_and(|(id, _)| id == old_id) =>
            {
                Disposition::Apply(new)
            }
            // A module rebuilt taking over the running instance has its
            // controls: what waited for that instance goes on to it.
            _ => match old_id.and_then(|id| self.modules.get_index_of(id.as_str())) {
                Some(new)
                    if follows_carry
                        && retired.carried.get(new) == Some(&true)
                        && retired.inherited.get(new) == Some(&true) =>
                {
                    Disposition::Apply(new)
                }
                _ => Disposition::Drop,
            },
        }
    }

    /// Sets input `port_idx` of the module at `module_idx` to `value`,
    /// skipping indices out of range. The port's name is copied into a stack
    /// buffer, since `Module::set_input` takes a name and the module cannot
    /// stay borrowed for it. Allocation-free as long as the module's own
    /// `set_input` is. A write to an input gliding to rest after an unpatch
    /// (see [`crate::invention::graph::releases`]) takes it over: the input lets go of the
    /// glide and holds the value written.
    pub(in crate::invention::graph) fn apply_input(
        &mut self,
        module_idx: usize,
        port_idx: usize,
        value: f32,
    ) {
        let Some((_, instance)) = self.modules.get_index_mut(module_idx) else {
            return;
        };
        let module = instance.module_mut();
        let mut name = [0u8; MAX_INPUT_PORT_NAME];
        let len = match module.inputs().get(port_idx) {
            Some(port) if port.len() <= MAX_INPUT_PORT_NAME => {
                name[..port.len()].copy_from_slice(port.as_bytes());
                port.len()
            }
            _ => return,
        };
        if !self.releases.is_empty() && self.releases.cancel(module_idx, port_idx) {
            module.set_input_connected(port_idx, false);
        }
        if let Ok(port) = std::str::from_utf8(&name[..len]) {
            let _ = module.set_input(port, value);
        }
    }
}
