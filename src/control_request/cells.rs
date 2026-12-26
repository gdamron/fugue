//! Applied control state, published for control threads to read back.

use std::sync::atomic::{AtomicU64, Ordering};

use super::automation::{AutomationSlots, EventQueue, EventReserve};
use super::hold::Holds;
use super::narrowed::Narrowed;
use super::outcome::Refusal;
use super::request::{ControlIndex, RtValue};
use super::staged::Staged;
use crate::Module;

/// Whether control `index` of `table` holds a state an instance taking over
/// carries on with: not an event, which fires once, nor a payload, which
/// its module keeps apart from its cell.
pub(crate) fn holds_state(table: &super::ControlTable, index: ControlIndex) -> bool {
    table
        .decl(index)
        .is_some_and(|(decl, _)| !decl.event && decl.kind != super::DeclKind::Payload)
}

/// The value each of a module's declared controls holds, published for
/// control threads to read back (`get_control`, describe).
///
/// # Writers
///
/// Before the module runs, the control thread building it is the only
/// writer: its initial state, and writes made before it is bound. Once it
/// runs, only the thread running it writes, through [`apply_declared`]:
/// the audio thread, or an offline render under its graph's lock. A
/// telemetry cell its module never writes may instead have a host thread
/// as its one writer (the agent's worker, its `request_count`). The
/// module's publication to the audio thread (its edit's push and pop in
/// the request queue) orders every earlier store before the audio thread's
/// first.
///
/// # What a reader sees
///
/// One cell holds one control, its kind and bits stored together in one
/// word, so a read is always a value the control held, never a torn one.
/// Stores are `Release` and loads `Acquire`, so a reader that sees a value
/// also sees every cell the same writer published before it. Cells are
/// otherwise independent: two controls read one after the other may straddle
/// an apply.
pub(crate) struct ControlCells {
    cells: Box<[AtomicU64]>,
    /// Writes automation made on the audio thread, waiting for the module
    /// to process (see [`super::automation`]).
    pub(crate) automation: AutomationSlots,
    /// Which tier holds each control against lower ones (see
    /// [`super::hold`]).
    pub(crate) holds: Holds,
    /// Plain writes waiting for the module to process (see
    /// [`super::staged`]).
    pub(crate) staged: Staged,
    /// What the piece narrows its controls to (see [`super::narrowed`]).
    narrowed: Narrowed,
}

impl ControlCells {
    /// Cells holding `values`, in control index order. Allocates: call it on
    /// a control thread, as the module is built.
    pub(crate) fn new(values: impl IntoIterator<Item = RtValue>) -> Self {
        Self::with_events(values, EventQueue::none())
    }

    /// Cells holding `values` whose module queues its event controls'
    /// automation writes, every one kept in the order made, up to
    /// `capacity` a block, rather than coalescing them (see
    /// [`super::automation`]): a note is not lost to another at the same
    /// step. The last places of `reserve` are kept for its control, a
    /// release. Allocates: control thread.
    pub(crate) fn queuing_events(
        values: impl IntoIterator<Item = RtValue>,
        capacity: usize,
        reserve: Option<EventReserve>,
    ) -> Self {
        Self::with_events(values, EventQueue::new(capacity, reserve))
    }

    /// Whether an automation write is waiting for the module to take it
    /// (see [`super::automation`]). One `Relaxed` load.
    pub(crate) fn automation_waiting(&self) -> bool {
        self.automation.waiting()
    }

    fn with_events(values: impl IntoIterator<Item = RtValue>, events: EventQueue) -> Self {
        let cells: Box<[AtomicU64]> = values
            .into_iter()
            .map(|value| AtomicU64::new(encode(value)))
            .collect();
        let automation = AutomationSlots::new(cells.len(), events);
        let holds = Holds::new(cells.len());
        let staged = Staged::new(cells.len());
        Self {
            cells,
            automation,
            holds,
            staged,
            narrowed: Narrowed::default(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.cells.len()
    }

    /// Whether the module plays every event written, in order, rather than
    /// the last at a step (see [`Self::queuing_events`]).
    pub(crate) fn queues_events(&self) -> bool {
        self.automation.queues_events()
    }

    /// Takes `other`'s value of every control of `table` that holds a
    /// state, the cells of an instance taking over from the one `other`
    /// belongs to (the same table): an event's and a payload's are left as
    /// built. A value outside what narrows these cells is held within it.
    /// Allocation- and lock-free.
    pub(crate) fn take_states_from(&self, other: &ControlCells, table: &super::ControlTable) {
        for index in (0..self.len().min(other.len())).map(|i| ControlIndex(i as u16)) {
            if !holds_state(table, index) {
                continue;
            }
            if let Some(value) = other.load(index) {
                self.publish(index, self.hold_narrowed(index, value));
            }
        }
    }

    /// Publishes `value` as the value `index` holds. Wait-free, allocation-
    /// and lock-free; an index past the table is ignored.
    #[inline]
    pub(crate) fn publish(&self, index: ControlIndex, value: RtValue) {
        if let Some(cell) = self.cells.get(usize::from(index.0)) {
            cell.store(encode(value), Ordering::Release);
        }
    }

    /// The value `index` holds, or `None` past the table.
    #[inline]
    pub(crate) fn load(&self, index: ControlIndex) -> Option<RtValue> {
        let cell = self.cells.get(usize::from(index.0))?;
        Some(decode(cell.load(Ordering::Acquire)))
    }

    /// Narrows number control `index` to `range`, or lifts what narrows it:
    /// every write from then on is held within it. What the control holds
    /// stays, for the caller to write again. Allocates the first time:
    /// control thread.
    pub(crate) fn narrow(&self, index: ControlIndex, range: Option<(f32, f32)>) {
        self.make_range_room();
        self.renarrow(index, range);
    }

    /// Makes room for a range on each control. Allocates the first time:
    /// control thread.
    pub(crate) fn make_range_room(&self) {
        self.narrowed.make_room(self.len());
    }

    /// [`Self::narrow`] once there is room; without, it does nothing.
    /// Allocation- and lock-free.
    pub(crate) fn renarrow(&self, index: ControlIndex, range: Option<(f32, f32)>) {
        self.narrowed.set(index, range);
    }

    /// What the piece narrows `index` to. Allocation- and lock-free.
    #[inline]
    pub(crate) fn narrowed(&self, index: ControlIndex) -> Option<(f32, f32)> {
        self.narrowed.get(index)
    }

    /// Whether the piece has narrowed any control here.
    pub(crate) fn narrows(&self) -> bool {
        self.narrowed.any()
    }

    /// `value`, a write to `index`, held within what the piece narrows it
    /// to. Allocation- and lock-free.
    #[inline]
    pub(crate) fn hold_narrowed(&self, index: ControlIndex, value: RtValue) -> RtValue {
        self.narrowed.hold(index, value)
    }

    /// The write staged on `index`, else the value it holds.
    #[inline]
    pub(crate) fn current(&self, index: ControlIndex) -> Option<RtValue> {
        self.staged.held(index).or_else(|| self.load(index))
    }
}

/// Applies `value`, held within what the piece narrows the control to, to
/// declared control `control` of `module`, and publishes what the control
/// then holds. The one way a declared control changes once
/// its module runs: allocation-, free- and lock-free as long as the
/// module's [`apply`](Module::apply) is.
#[inline]
pub(crate) fn apply_declared<M: Module + ?Sized>(
    module: &mut M,
    control: ControlIndex,
    value: RtValue,
) -> Result<(), Refusal> {
    let value = match module.declared() {
        Some((_, cells)) => cells.hold_narrowed(control, value),
        None => value,
    };
    let applied = module.apply(control, value)?;
    if let Some((_, cells)) = module.declared() {
        cells.publish(control, applied);
    }
    Ok(())
}

/// Applies to a module being built what its own cells hold, clamped as a
/// write is: every control but its events, its payloads and those in
/// `except`.
pub(crate) fn apply_held<M: Module + ?Sized>(module: &mut M, except: &[ControlIndex]) {
    let count = module.declared().map_or(0, |(_, cells)| cells.len());
    for index in (0..count).map(|index| ControlIndex(index as u16)) {
        let held = module
            .declared()
            .filter(|(table, _)| holds_state(table, index) && !except.contains(&index))
            .and_then(|(_, cells)| cells.load(index));
        if let Some(value) = held {
            // Telemetry refuses it: its module publishes that itself.
            let _ = apply_declared(module, index, value);
        }
    }
}

const F32: u64 = 0;
const U32: u64 = 1;
const I32: u64 = 2;
const BOOL: u64 = 3;

#[inline]
pub(super) fn encode(value: RtValue) -> u64 {
    let (tag, bits) = match value {
        RtValue::F32(value) => (F32, value.to_bits()),
        RtValue::U32(value) => (U32, value),
        RtValue::I32(value) => (I32, value as u32),
        RtValue::Bool(value) => (BOOL, u32::from(value)),
    };
    (tag << 32) | u64::from(bits)
}

#[inline]
pub(super) fn decode(word: u64) -> RtValue {
    let bits = word as u32;
    match word >> 32 {
        F32 => RtValue::F32(f32::from_bits(bits)),
        U32 => RtValue::U32(bits),
        I32 => RtValue::I32(bits as i32),
        _ => RtValue::Bool(bits != 0),
    }
}

#[cfg(test)]
mod tests;
