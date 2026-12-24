//! What stands on each of a module's controls, and what waits staged there.
//!
//! # A slot's states
//!
//! - **Free**: `hold` is [`FREE`]. Nothing stands on the control.
//! - **Applied**: `hold` is the word of the write that last applied, and
//!   `held` is [`EMPTY`]. It stands at sample `at` alone.
//! - **Staged**: `held` is a value. The write stands at `at` as an applied
//!   one does, and its setter still has to run.
//!
//! Any slot may keep an `earlier` value too, read only while a write is
//! staged; [`EMPTY`] is none. The fields a state does not name are stale.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::{Applying, Before};
use crate::control_request::cells::{decode, encode};
use crate::control_request::chains::Chains;
use crate::control_request::hold::{rank_of, Rank, Standing, FREE};
use crate::control_request::outcome::{Outcome, Outcomes};
use crate::control_request::request::{ControlIndex, RequestId, RtValue};

/// No value: no tag [`encode`] makes.
const EMPTY: u64 = u64::MAX;

/// One control's slot (see the module docs).
#[derive(Default)]
pub(super) struct Slot {
    /// The value its setter takes.
    value: AtomicU64,
    /// The value as its module will hold it, for readers.
    held: AtomicU64,
    id: AtomicU64,
    /// The sample the write applies at, and the one it was due at.
    at: AtomicU64,
    due: AtomicU64,
    /// Whether it is reported as a timed request.
    timed: AtomicBool,
    /// The hold word the write took, and the one it replaced.
    hold: AtomicU64,
    prev: AtomicU64,
    /// The value of a write due earlier that gave way or lost to it here
    /// at its sample (a fresh stage clears it), its due sample and hold
    /// word: in force between the two, for an event due there
    /// ([`Before::event`]).
    earlier: AtomicU64,
    earlier_due: AtomicU64,
    earlier_hold: AtomicU64,
}

/// A write taken from its slot to flush.
pub(super) struct Write {
    pub(super) control: ControlIndex,
    pub(super) value: RtValue,
    pub(super) id: RequestId,
    pub(super) outcome: Outcome,
    pub(super) timed: bool,
    pub(super) hold: u64,
    pub(super) prev: u64,
}

impl Slot {
    fn new() -> Self {
        Self {
            held: AtomicU64::new(EMPTY),
            earlier: AtomicU64::new(EMPTY),
            ..Self::default()
        }
    }

    #[inline]
    pub(super) fn is_staged(&self) -> bool {
        self.held.load(Relaxed) != EMPTY
    }

    /// Whether a write is staged here for sample `at`.
    #[inline]
    fn is_staged_at(&self, at: u64) -> bool {
        self.is_staged() && self.at.load(Relaxed) == at
    }

    /// Whether a write is staged here for a sample other than `at`.
    #[inline]
    pub(super) fn is_staged_off(&self, at: u64) -> bool {
        self.is_staged() && self.at.load(Relaxed) != at
    }

    /// The write standing here, if it applies at a sample `at` takes, by
    /// what decides between two: its due sample, rank and receipt.
    #[inline]
    pub(super) fn standing(&self, at: impl Fn(u64) -> bool) -> Option<(u64, Rank, u64)> {
        let rank = rank_of(self.hold.load(Relaxed))?;
        let due = self.due.load(Relaxed);
        at(self.at.load(Relaxed)).then(|| (due, rank, self.id.load(Relaxed)))
    }

    /// Records the write `applying` names, of `standing`, as the one
    /// standing here.
    #[inline]
    pub(super) fn stand(&self, standing: Standing, applying: Applying) {
        self.at.store(applying.at, Relaxed);
        self.due.store(standing.due, Relaxed);
        self.id.store(applying.id.0, Relaxed);
        self.hold.store(standing.word(), Relaxed);
    }

    /// Stages `value` for the setter, read as `held` until it runs.
    /// `replaced` is the hold word the write took over; none for one in
    /// the place of a write that gave way here, as if that had not applied:
    /// it replaced the same word.
    #[inline]
    pub(super) fn stage(
        &self,
        (value, held): (RtValue, RtValue),
        (standing, applying): (Standing, Applying),
        replaced: Option<u64>,
    ) {
        if let Some(prev) = replaced {
            self.prev.store(prev, Relaxed);
            // Only a write given way at this sample is read in its place.
            self.earlier.store(EMPTY, Relaxed);
        }
        self.value.store(encode(value), Relaxed);
        self.held.store(encode(held), Relaxed);
        self.stand(standing, applying);
        self.timed.store(applying.timed, Relaxed);
    }

    /// Frees the slot of a write its module refused: it stands no more.
    pub(super) fn free(&self) {
        self.hold.store(FREE, Relaxed);
    }

    /// The value kept here, by what decides between two (`contest`);
    /// of two alike, the later received wins.
    fn earlier_key(&self) -> Option<(u64, Rank)> {
        let kept = self.earlier.load(Relaxed) != EMPTY;
        let rank = rank_of(self.earlier_hold.load(Relaxed)).filter(|_| kept)?;
        Some((self.earlier_due.load(Relaxed), rank))
    }

    /// Keeps `value`, of `standing` and losing to the write here, for an
    /// event due between them to read ([`Self::take_earlier`]) while that
    /// one stays staged, unless the one kept would have set it after.
    pub(super) fn keep_earlier(&self, standing: Standing, value: RtValue) {
        let mine = (standing.due, standing.rank);
        if self.earlier_key().is_none_or(|kept| kept <= mine) {
            self.earlier.store(encode(value), Relaxed);
            self.earlier_due.store(standing.due, Relaxed);
            self.earlier_hold.store(standing.word(), Relaxed);
        }
    }

    /// The value the write staged here replaced, if due by `due` (then in
    /// force), taken so it runs once.
    fn take_earlier(&self, due: u64) -> Option<RtValue> {
        if self.earlier_due.load(Relaxed) > due {
            return None;
        }
        let word = self.earlier.swap(EMPTY, Relaxed);
        (word != EMPTY).then(|| decode(word))
    }

    /// Settles the write staged here at `at` as losing to one of
    /// `winner`'s, its setter never run; the winner takes its hold over,
    /// as it would from one applied. Whether one was staged.
    pub(super) fn give_way(
        &self,
        at: u64,
        (due, winner): (u64, Rank),
        outcomes: &mut Outcomes,
    ) -> bool {
        let staged = self.is_staged_at(at);
        let (Some(rank), true) = (rank_of(self.hold.load(Relaxed)), staged) else {
            return false;
        };
        let earlier = self.due.load(Relaxed);
        let value = (earlier < due).then(|| self.value.load(Relaxed));
        self.earlier.store(value.unwrap_or(EMPTY), Relaxed);
        self.earlier_due.store(earlier, Relaxed);
        self.earlier_hold.store(self.hold.load(Relaxed), Relaxed);
        self.held.store(EMPTY, Relaxed);
        self.free();
        let id = RequestId(self.id.load(Relaxed));
        outcomes.flushed(id, rank.loses_to(winner), self.timed.load(Relaxed));
        true
    }

    /// Takes the write staged here to run its setter; none when it gave
    /// way.
    fn take(&self, control: ControlIndex) -> Option<Write> {
        if self.held.swap(EMPTY, Relaxed) == EMPTY {
            return None;
        }
        let (at, due) = (self.at.load(Relaxed), self.due.load(Relaxed));
        Some(Write {
            control,
            value: decode(self.value.load(Relaxed)),
            id: RequestId(self.id.load(Relaxed)),
            outcome: Outcome::applied(at, due),
            timed: self.timed.load(Relaxed),
            hold: self.hold.load(Relaxed),
            prev: self.prev.load(Relaxed),
        })
    }
}

/// What a flush does at one place in the order staged.
pub(super) enum Turn {
    /// The write runs now.
    Run(Write),
    /// The write runs after the one flushed for, and stays staged. The
    /// value it replaced here runs now, for an event that reads it.
    Wait(Option<(ControlIndex, RtValue)>),
    /// The write gave way: nothing runs.
    Gone,
}

/// One module's staged writes: a slot per declared control, and the
/// controls staged, in order.
pub(crate) struct Staged {
    slots: Box<[Slot]>,
    order: Box<[AtomicU16]>,
    len: AtomicUsize,
}

impl Staged {
    pub(in crate::control_request) fn new(len: usize) -> Self {
        Self {
            slots: (0..len).map(|_| Slot::new()).collect(),
            order: (0..len).map(|_| AtomicU16::new(0)).collect(),
            len: AtomicUsize::new(0),
        }
    }

    /// How many places the order holds, those that gave way included.
    pub(super) fn len(&self) -> usize {
        self.len.load(Relaxed)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub(super) fn slot(&self, control: ControlIndex) -> Option<&Slot> {
        self.slots.get(usize::from(control.0))
    }

    /// The slots in the order staged, those that gave way included.
    fn listed(&self) -> impl Iterator<Item = &Slot> {
        self.order[..self.len()]
            .iter()
            .filter_map(|control| self.slot(ControlIndex(control.load(Relaxed))))
    }

    /// Whether every write still staged is for sample `at` (none when
    /// `at` is none).
    pub(crate) fn waits_only_at(&self, at: Option<u64>) -> bool {
        self.listed()
            .all(|slot| !slot.is_staged() || at.is_some_and(|at| slot.is_staged_at(at)))
    }

    /// Whether a condition waits on a write staged here.
    pub(super) fn watched(&self, chains: &Chains) -> bool {
        self.listed()
            .any(|slot| slot.is_staged() && chains.watching(RequestId(slot.id.load(Relaxed))))
    }

    /// The write staged on `index`, as its module will hold it.
    #[inline]
    pub(crate) fn held(&self, index: ControlIndex) -> Option<RtValue> {
        let word = self.slot(index)?.held.load(Relaxed);
        (word != EMPTY).then(|| decode(word))
    }

    /// Lists `control`, just staged, last.
    pub(super) fn push(&self, control: ControlIndex) {
        let len = self.len();
        debug_assert!(len < self.order.len(), "one staged write a control");
        self.order[len].store(control.0, Relaxed);
        self.len.store(len + 1, Relaxed);
    }

    /// What flushing for `than` (everything when none) does with the write
    /// at `position` in the order: one standing at `than`'s sample and
    /// stronger than it waits, moved to place `kept`.
    pub(super) fn turn(&self, position: usize, kept: usize, than: Option<Before>) -> Turn {
        let Some(control) = self.order.get(position) else {
            return Turn::Gone;
        };
        let control = ControlIndex(control.load(Relaxed));
        let Some(slot) = self.slot(control) else {
            return Turn::Gone;
        };
        // One that gave way stands no more (its slot is free).
        let stronger = |than: &Before| {
            slot.standing(|at| at == than.at)
                .is_some_and(|theirs| theirs > than.key)
        };
        if let Some(than) = than.filter(stronger) {
            self.order[kept].store(control.0, Relaxed);
            let earlier = match than.event {
                true => slot.take_earlier(than.key.0),
                false => None,
            };
            return Turn::Wait(earlier.map(|value| (control, value)));
        }
        slot.take(control).map_or(Turn::Gone, Turn::Run)
    }

    /// Ends a flush that kept the first `kept` places of the order.
    pub(super) fn keep(&self, kept: usize) {
        self.len.store(kept, Relaxed);
    }
}
