//! Automation: control writes made on the audio thread itself.
//!
//! A control scheduler runs inside the graph, on the audio thread, so it
//! cannot submit requests (submitting takes the publisher lock). It writes
//! its targets' automation slots instead, and the graph takes each
//! module's slots just before the module processes, applying them through
//! [`apply_declared`] like any request. A development's control has no
//! slot of its own: its writes land in the slots of the inner controls it
//! aliases, taken as each inner module processes.
//!
//! Both ends run on the audio thread, in one block's process order: the
//! graph orders a scheduler before its targets, or runs both sample by
//! sample in a feedback group. So the slots need no ordering of their own
//! and use `Relaxed` throughout; control threads never touch them. A slot
//! holds only the latest write, so writes coalesce per block (per sample in
//! a feedback group), last one wins. A refused write is counted, never
//! formatted.
//!
//! A write to a control a higher tier holds (see [`super::hold`]) is
//! dropped and counted, never stored, and its writer told, so a ramp is
//! abandoned and a ramp's next start reads the held value. A schedule entry
//! firing is automation's next event on its control ([`Automation::begin`]):
//! it frees the control first, and replaces every ramp an earlier entry on
//! it started, whoever played either (see [`Automation::begun`]).
//!
//! A module whose events must each play, a chord's notes at one step,
//! queues them instead of coalescing them (see [`events`]). Writes taken
//! late (a target in a feedback group with its schedule's clock takes a
//! segment's entries at its end) can span several samples: a value written
//! for a later sample than an event already queued is queued behind it,
//! so it applies after it, as it would have on time (a release written a
//! step after a note off never reaches back to it).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use super::cells::{apply_declared, decode, encode, ControlCells};
use super::declare::{held_number, integer_domain, DeclKind};
use super::event::EventCounter;
use super::hold::frame_zero;
use super::request::{ControlIndex, RtValue};
use super::target_map::TargetMap;
use crate::Module;

mod events;
#[cfg(test)]
mod late_tests;
#[cfg(test)]
mod order_tests;

use events::NO_SAMPLE;
pub(crate) use events::{EventQueue, EventReserve};

/// An empty slot: no tag [`encode`] makes.
const EMPTY: u64 = u64::MAX;

/// Orders every entry's begin (see [`Automation::begun`]), across graphs.
static BEGINS: AtomicU64 = AtomicU64::new(1);

/// One module's automation slots, one per declared control.
pub(crate) struct AutomationSlots {
    slots: Box<[AtomicU64]>,
    /// Per control, when a schedule entry last began on it (see
    /// [`Automation::begun`]).
    begun: Box<[AtomicU64]>,
    /// Writes to event controls, each kept, for a module that queues
    /// them; empty for one whose events coalesce in their slots.
    events: EventQueue,
    pending: AtomicBool,
    refused: EventCounter,
    overridden: EventCounter,
}

impl AutomationSlots {
    pub(super) fn new(len: usize, events: EventQueue) -> Self {
        Self {
            slots: (0..len).map(|_| AtomicU64::new(EMPTY)).collect(),
            begun: (0..len).map(|_| AtomicU64::new(0)).collect(),
            events,
            pending: AtomicBool::new(false),
            refused: EventCounter::new(),
            overridden: EventCounter::new(),
        }
    }

    /// Whether a write is waiting for the module to take it.
    #[inline]
    pub(super) fn waiting(&self) -> bool {
        self.pending.load(Ordering::Relaxed)
    }

    /// Whether event writes are queued, each kept, rather than coalesced.
    pub(super) fn queues_events(&self) -> bool {
        self.events.queues()
    }

    /// Stores a write in `index`'s slot, or queues it when `index` is an
    /// event and the module queues its events (counted refused when there
    /// is no room), or when it is a value for a later sample than an event
    /// queued (in its slot after all when there is no room).
    fn write(&self, index: ControlIndex, value: RtValue, event: bool) {
        if usize::from(index.0) >= self.slots.len() {
            return;
        }
        let at = frame_zero().unwrap_or(NO_SAMPLE);
        if event && self.events.queues() {
            if !self.events.push(index, value, at) {
                self.refused.record();
                return;
            }
        } else if event || self.events.insert_value(index, value, at) != Some(true) {
            // In its slot: before every event, as one written on time for
            // its sample would be. With no room behind the events it
            // follows, it is still kept there rather than lost, the latest
            // write to its control.
            if !event {
                self.events.remove_values(index);
            }
            self.slots[usize::from(index.0)].store(encode(value), Ordering::Relaxed);
        }
        self.pending.store(true, Ordering::Relaxed);
    }

    /// The latest write to `index` waiting for the module to process: one
    /// queued behind an event, else its slot's.
    pub(crate) fn written(&self, index: ControlIndex) -> Option<RtValue> {
        let queued = (0..self.events.len())
            .rev()
            .filter_map(|position| self.events.get(position))
            .find(|(queued, _)| *queued == index);
        if let Some((_, value)) = queued {
            return Some(value);
        }
        let word = self
            .slots
            .get(usize::from(index.0))?
            .load(Ordering::Relaxed);
        (word != EMPTY).then(|| decode(word))
    }

    /// Automation writes refused so far: by the module, or as a value its
    /// control cannot hold (a fraction for an integer).
    #[cfg(test)]
    pub(crate) fn refused(&self) -> &EventCounter {
        &self.refused
    }

    /// Automation writes dropped so far because a higher tier held their
    /// control.
    #[cfg(test)]
    pub(crate) fn overridden(&self) -> &EventCounter {
        &self.overridden
    }
}

/// Applies every automation write waiting for `module`: its values in
/// control order, then its events' slots, then its queued events in the
/// order written, counting refusals. Everything waiting at one sample
/// falls due together, so an event reads the values written for it,
/// whichever came first; taken late, the queue's events of one sample
/// finish ([`Module::finish_events`]) before the writes of a later one. Call
/// it on the audio thread just before the module processes.
/// Allocation-, free- and lock-free; one `Relaxed` load, inlined, when
/// nothing is waiting: a group run a frame at a time asks every frame.
#[inline(always)]
pub(crate) fn take_automation<M: Module + ?Sized>(module: &mut M) {
    let cells = module.declared().map(|(_, cells)| cells);
    if cells.is_some_and(|cells| cells.automation.waiting()) {
        take_waiting(module);
    }
}

/// [`take_automation`] with something waiting.
#[inline(never)]
fn take_waiting<M: Module + ?Sized>(module: &mut M) {
    let Some((_, cells)) = module.declared() else {
        return;
    };
    cells.automation.pending.store(false, Ordering::Relaxed);
    let len = cells.len();
    for events in [false, true] {
        for index in 0..len {
            let index = ControlIndex(index as u16);
            let Some((table, cells)) = module.declared() else {
                return;
            };
            if table.decl(index).is_some_and(|(decl, _)| decl.event) != events {
                continue;
            }
            let Some(slot) = cells.automation.slots.get(usize::from(index.0)) else {
                continue;
            };
            let word = slot.swap(EMPTY, Ordering::Relaxed);
            if word != EMPTY && apply_declared(module, index, decode(word)).is_err() {
                if let Some((_, cells)) = module.declared() {
                    cells.automation.refused.record();
                }
            }
        }
    }
    let queued = match module.declared() {
        Some((_, cells)) => cells.automation.events.len(),
        None => return,
    };
    // Taken late, the queue spans samples: the events of each finish
    // before a later sample's writes apply, as on time.
    let mut unfinished = None::<u64>;
    for position in 0..queued {
        let Some(((index, value), (at, event))) = module.declared().and_then(|(_, cells)| {
            let events = &cells.automation.events;
            events.get(position).zip(events.sample(position))
        }) else {
            break;
        };
        if unfinished.is_some_and(|sounded| at != NO_SAMPLE && at > sounded) {
            module.finish_events();
            unfinished = None;
        }
        if event && at != NO_SAMPLE {
            unfinished = Some(at);
        }
        if apply_declared(module, index, value).is_err() {
            if let Some((_, cells)) = module.declared() {
                cells.automation.refused.record();
            }
        }
    }
    if let Some((_, cells)) = module.declared() {
        cells.automation.events.clear();
    }
}

/// One declared control as automation writes it: resolved on a control
/// thread, written from the audio thread.
#[derive(Clone)]
pub(crate) struct Automation {
    pub(crate) cells: Arc<ControlCells>,
    pub(crate) index: ControlIndex,
    pub(crate) kind: DeclKind,
    /// The range the module clamps a number to (see
    /// [`ControlDecl::clamp`](super::ControlDecl)), applied as it is
    /// written, so a ramp starting from a pending write starts where the
    /// module will be.
    pub(crate) clamp: Option<(f32, f32)>,
    /// An event (see [`ControlDecl::event`](super::ControlDecl)): a write
    /// fires it, so it is jumped to and never ramped. A development's is an
    /// event when any alias is.
    pub(crate) event: bool,
    /// A number its module truncates as it applies it (see
    /// [`ControlDecl::whole`](super::ControlDecl)), held truncated as it is
    /// written, for the same reason.
    pub(crate) whole: bool,
    /// A development's control: the inner controls it aliases, in order.
    /// A write lands in each alias's own slot, never in these cells, so
    /// every key reaching an inner control writes the same slot, in the
    /// order the writes are made (a bank-wide key and a per-voice key, last
    /// write wins), and reads it back from there. `None` for a module's own
    /// control.
    ///
    /// When any alias maps what it is written (see [`Self::map`]), the
    /// development's control keeps the value written in its own cell and
    /// reads back, and ramps on, from there: no alias holds it.
    pub(crate) aliases: Option<Arc<[Automation]>>,
    /// An alias of a development's control reached over a `target_range`:
    /// each number written to it is mapped into the inner control's units
    /// first (see [`TargetMap`]). `None` everywhere else.
    pub(crate) map: Option<TargetMap>,
}

impl Automation {
    /// Writes a number: as is to a number control, to an integer control
    /// only when whole and in its domain (otherwise counted refused). A
    /// clamping control holds it clamped, and a whole number truncated, as
    /// its module will, each within what the piece narrows it to; a
    /// development's hands it to each alias as is, to hold for itself.
    /// Returns whether it was let through: false when a higher tier holds
    /// the control (every alias, for a development), and it was dropped.
    #[inline]
    pub(crate) fn write_number(&self, value: f32) -> bool {
        let value = match &self.map {
            Some(map) => map.forward(value),
            None => value,
        };
        let value = match self.kind {
            DeclKind::Number { .. } => {
                let whole = self.whole && self.aliases.is_none();
                Some(RtValue::F32(held_number(value, whole, self.clamp)))
            }
            DeclKind::Integer { min, max } => {
                let (low, high) = integer_domain(min, max, self.clamp);
                let whole = value.fract() == 0.0 && value >= low as f32 && value <= high as f32;
                let held = match (self.clamp, &self.aliases) {
                    (Some(_), None) => (value as i32).clamp(min, max),
                    _ => value as i32,
                };
                whole.then_some(RtValue::I32(held))
            }
            _ => None,
        };
        self.write(value.map(|value| self.cells.hold_narrowed(self.index, value)))
    }

    /// Writes a boolean to a boolean control (otherwise counted refused).
    /// Returns whether it was let through, as [`Self::write_number`] does.
    #[inline]
    pub(crate) fn write_bool(&self, value: bool) -> bool {
        let value = (self.kind == DeclKind::Bool).then_some(RtValue::Bool(value));
        self.write(value)
    }

    /// Automation's next scheduled event on this control (a schedule entry
    /// firing on frame `frame` of its module's processing): frees it from
    /// any hold a higher tier took, unless that write was due at the
    /// entry's sample or after it (see `Holds::release`), so the writes
    /// that follow apply. Call it before the entry's first write, or
    /// before reading where its ramp starts.
    #[inline]
    pub(crate) fn begin(&self, frame: usize) {
        self.cells.holds.release(self.index, frame);
        if let Some(begun) = self.cells.automation.begun.get(usize::from(self.index.0)) {
            begun.store(BEGINS.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        }
        for alias in self.aliases.iter().flat_map(|aliases| aliases.iter()) {
            alias.begin(frame);
        }
    }

    /// When a schedule entry last began on this control, through any key
    /// reaching it (a development's control, its aliases' too), from any
    /// table, whoever plays it: 0 for never, later begins larger. A ramp
    /// started on an entry notes it and ends once it grows: a newer entry
    /// on the control replaced it. A module rebuilt in its place starts at
    /// 0, so a ramp carries on onto it.
    #[inline]
    pub(crate) fn begun(&self) -> u64 {
        let own = (self.cells.automation.begun.get(usize::from(self.index.0)))
            .map_or(0, |begun| begun.load(Ordering::Relaxed));
        self.aliases
            .iter()
            .flat_map(|aliases| aliases.iter())
            .fold(own, |latest, alias| latest.max(alias.begun()))
    }

    /// Whether this is a development's control an alias of which maps
    /// what it is written (see [`Self::aliases`]).
    #[inline]
    fn mapped(&self) -> bool {
        (self.aliases.iter().flat_map(|aliases| aliases.iter())).any(|alias| alias.map.is_some())
    }

    fn write(&self, value: Option<RtValue>) -> bool {
        match (value, &self.aliases) {
            (None, _) => {
                self.cells.automation.refused.record();
                true
            }
            // Checked against the development's own kind first, which every
            // alias takes all of: each then holds it as its own kind does.
            (Some(value), Some(aliases)) => {
                let through = aliases.iter().fold(false, |through, alias| {
                    let alias_through = match value {
                        RtValue::F32(number) => alias.write_number(number),
                        RtValue::I32(whole) => alias.write_number(whole as f32),
                        RtValue::Bool(flag) => alias.write_bool(flag),
                        _ => alias.write(None),
                    };
                    through | alias_through
                });
                // A mapped control keeps what it was written, as no alias
                // holds it (see `aliases`).
                if through && self.mapped() {
                    self.cells.publish(self.index, value);
                }
                through
            }
            (Some(_), None) if self.cells.holds.holds_off_automation(self.index) => {
                self.cells.automation.overridden.record();
                false
            }
            (Some(value), None) => {
                self.cells.automation.write(self.index, value, self.event);
                true
            }
        }
    }

    /// The control's value as automation last left it: its latest write
    /// this block, else what it holds. A ramp starts from here. A
    /// development's control reads its first alias, whichever key wrote it,
    /// unless it maps what it writes: then its own value.
    #[inline]
    pub(crate) fn current(&self) -> Option<f32> {
        if let Some(aliases) = &self.aliases {
            if !self.mapped() {
                return aliases.first()?.current();
            }
        }
        let value = self
            .cells
            .automation
            .written(self.index)
            .or_else(|| self.cells.current(self.index))?;
        match value {
            RtValue::F32(value) => Some(value),
            RtValue::I32(value) => Some(value as f32),
            _ => None,
        }
    }

    /// A value outside `range` that a number written here within it would
    /// replace: its own, or that of a control it reaches as is. Control
    /// thread before its module plays, or audio thread: allocation-, free-
    /// and lock-free.
    pub(crate) fn outside(&self, (min, max): (f32, f32)) -> Option<f32> {
        let reached = || {
            let mut unmapped = self.aliases.iter().flat_map(|aliases| aliases.iter());
            unmapped.find_map(|alias| match alias.map {
                Some(_) => None,
                None => alias.outside((min, max)),
            })
        };
        let own = self.current().filter(|own| !(min..=max).contains(own));
        own.or_else(reached)
    }
}
