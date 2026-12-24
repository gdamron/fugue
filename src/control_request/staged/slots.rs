//! What stands on each of a module's controls, and what waits staged there.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::{Applying, Before};
use crate::control_request::cells::{decode, encode};
use crate::control_request::chains::Chains;
use crate::control_request::hold::{rank_of, Rank, Standing};
use crate::control_request::outcome::{Outcome, Outcomes};
use crate::control_request::request::{ControlIndex, RequestId, RtValue};

/// No write staged: no tag [`encode`] makes.
pub(super) const EMPTY: u64 = u64::MAX;

/// A control's staged write, and the write standing on it at sample `at`:
/// the one staged, else the last applied at once (none while `hold` is 0).
#[derive(Default)]
pub(super) struct Slot {
    /// The value its setter takes.
    pub(super) value: AtomicU64,
    /// The value as its module will hold it, for readers: [`EMPTY`] when
    /// nothing is staged.
    pub(super) held: AtomicU64,
    pub(super) id: AtomicU64,
    pub(super) at: AtomicU64,
    pub(super) due: AtomicU64,
    pub(super) timed: AtomicBool,
    /// The hold word the write took, and the one it replaced.
    pub(super) hold: AtomicU64,
    pub(super) prev: AtomicU64,
    /// The value of a write due earlier that gave way or lost to it here
    /// at its sample ([`EMPTY`] when none; a fresh stage clears it), its
    /// due sample and hold word: in force between the two, for an event
    /// due there ([`Before::event`]).
    pub(super) earlier: AtomicU64,
    earlier_due: AtomicU64,
    earlier_hold: AtomicU64,
}

impl Slot {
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

    /// The value kept here, by what decides between two ([`super::contest`]);
    /// of two alike, the later received wins.
    fn earlier_key(&self) -> Option<(u64, Rank)> {
        let kept = self.earlier.load(Relaxed) != EMPTY;
        let rank = rank_of(self.earlier_hold.load(Relaxed)).filter(|_| kept)?;
        Some((self.earlier_due.load(Relaxed), rank))
    }

    /// Keeps `value`, of `standing` and losing to the write here, for an
    /// event due between them to read ([`Staged::earlier_by`]) while that
    /// one stays staged, unless the one kept would have set it after.
    pub(super) fn keep_earlier(&self, standing: Standing, value: RtValue) {
        let mine = (standing.due, standing.rank);
        if self.earlier_key().is_none_or(|kept| kept <= mine) {
            self.earlier.store(encode(value), Relaxed);
            self.earlier_due.store(standing.due, Relaxed);
            self.earlier_hold.store(standing.word(), Relaxed);
        }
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
        let staged = self.held.load(Relaxed) != EMPTY && self.at.load(Relaxed) == at;
        let (Some(rank), true) = (rank_of(self.hold.load(Relaxed)), staged) else {
            return false;
        };
        let earlier = self.due.load(Relaxed);
        let value = (earlier < due).then(|| self.value.load(Relaxed));
        self.earlier.store(value.unwrap_or(EMPTY), Relaxed);
        self.earlier_due.store(earlier, Relaxed);
        self.earlier_hold.store(self.hold.load(Relaxed), Relaxed);
        self.held.store(EMPTY, Relaxed);
        self.hold.store(0, Relaxed);
        let id = RequestId(self.id.load(Relaxed));
        outcomes.flushed(id, rank.loses_to(winner), self.timed.load(Relaxed));
        true
    }
}

/// One module's staged writes: a slot per declared control, and the
/// controls staged, in order.
pub(crate) struct Staged {
    pub(super) slots: Box<[Slot]>,
    order: Box<[AtomicU16]>,
    pub(super) len: AtomicUsize,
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

impl Staged {
    pub(in crate::control_request) fn new(len: usize) -> Self {
        let slots: Box<[Slot]> = (0..len)
            .map(|_| Slot {
                held: AtomicU64::new(EMPTY),
                earlier: AtomicU64::new(EMPTY),
                ..Slot::default()
            })
            .collect();
        Self {
            slots,
            order: (0..len).map(|_| AtomicU16::new(0)).collect(),
            len: AtomicUsize::new(0),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len.load(Relaxed) == 0
    }

    /// Whether every write still staged is for sample `at` (none when
    /// `at` is none).
    pub(crate) fn waits_only_at(&self, at: Option<u64>) -> bool {
        let len = self.len.load(Relaxed);
        self.order.iter().take(len).all(|control| {
            let slot = self.slots.get(usize::from(control.load(Relaxed)));
            slot.is_none_or(|slot| {
                slot.held.load(Relaxed) == EMPTY || Some(slot.at.load(Relaxed)) == at
            })
        })
    }

    /// Whether a condition waits on a write staged here.
    pub(super) fn watched(&self, chains: &Chains) -> bool {
        let len = self.len.load(Relaxed);
        self.order.iter().take(len).any(|control| {
            let slot = self.slots.get(usize::from(control.load(Relaxed)));
            slot.is_some_and(|slot| {
                slot.held.load(Relaxed) != EMPTY
                    && chains.watching(RequestId(slot.id.load(Relaxed)))
            })
        })
    }

    /// The write staged on `index`, as its module will hold it.
    #[inline]
    pub(crate) fn held(&self, index: ControlIndex) -> Option<RtValue> {
        let word = self.slots.get(usize::from(index.0))?.held.load(Relaxed);
        (word != EMPTY).then(|| decode(word))
    }

    pub(super) fn push(&self, control: ControlIndex) {
        let len = self.len.load(Relaxed);
        debug_assert!(len < self.order.len(), "one staged write a control");
        self.order[len].store(control.0, Relaxed);
        self.len.store(len + 1, Relaxed);
    }

    /// Whether the `position`th write staged runs after `than`, at its
    /// sample, moving it to place `kept` if so.
    pub(super) fn keeps(&self, position: usize, kept: usize, than: Option<Before>) -> bool {
        let (Some(than), Some(control)) = (than, self.order.get(position)) else {
            return false;
        };
        let control = control.load(Relaxed);
        // One that gave way stands no more (its hold is 0).
        let stronger = (self.slots.get(usize::from(control)))
            .and_then(|slot| slot.standing(|at| at == than.at))
            .is_some_and(|theirs| theirs > than.key);
        if stronger {
            self.order[kept].store(control, Relaxed);
        }
        stronger
    }

    /// The value a write staged on the `kept`th control listed replaced,
    /// if due by `due` (then in force), taken so it runs once.
    pub(super) fn earlier_by(&self, kept: usize, due: u64) -> Option<(ControlIndex, RtValue)> {
        let control = ControlIndex(self.order.get(kept)?.load(Relaxed));
        let slot = self.slots.get(usize::from(control.0))?;
        if slot.earlier_due.load(Relaxed) > due {
            return None;
        }
        let word = slot.earlier.swap(EMPTY, Relaxed);
        (word != EMPTY).then(|| (control, decode(word)))
    }

    /// Takes the `position`th write staged, emptying its slot (none for
    /// one that gave way).
    pub(super) fn take(&self, position: usize) -> Option<Write> {
        let control = ControlIndex(self.order.get(position)?.load(Relaxed));
        let slot = self.slots.get(usize::from(control.0))?;
        if slot.held.swap(EMPTY, Relaxed) == EMPTY {
            return None;
        }
        let (at, due) = (slot.at.load(Relaxed), slot.due.load(Relaxed));
        Some(Write {
            control,
            value: decode(slot.value.load(Relaxed)),
            id: RequestId(slot.id.load(Relaxed)),
            outcome: Outcome::applied(at, due),
            timed: slot.timed.load(Relaxed),
            hold: slot.hold.load(Relaxed),
            prev: slot.prev.load(Relaxed),
        })
    }
}
