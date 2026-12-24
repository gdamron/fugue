//! What the drain keeps of staging as requests apply: the request applying,
//! how many writes wait, and since when a held edit did.

use super::super::outcome::{Outcome, Outcomes};
use super::super::request::RequestId;

/// The request about to apply (see [`Outcomes::applying`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Applying {
    pub(crate) id: RequestId,
    /// Whether it is reported as a timed request.
    pub(crate) timed: bool,
    /// The sample it applies at, reported late when due before it.
    pub(crate) at: u64,
    /// The sample it was due at.
    pub(crate) due: u64,
}

/// See the module docs.
#[derive(Debug, Default)]
pub(crate) struct Staging {
    applying: Option<Applying>,
    parked: bool,
    staged: usize,
    held: Option<u64>,
    since: Option<u64>,
}

impl Staging {
    /// Whether the settle being recorded is a staged write's, sent at its flush.
    pub(in crate::control_request) fn settled(&mut self) -> bool {
        self.applying = None;
        std::mem::take(&mut self.parked)
    }
}

impl Outcomes {
    /// Names the request applying next, so the graph may stage its write.
    pub(crate) fn applying(&mut self, applying: Applying) {
        self.staging.applying = Some(applying);
    }

    /// The request [`Self::applying`] named, once.
    pub(crate) fn take_applying(&mut self) -> Option<Applying> {
        self.staging.applying.take()
    }

    /// Notes that the write applying was staged.
    pub(super) fn park(&mut self) {
        self.staging.parked = true;
        self.staging.staged += 1;
    }

    /// Reports a staged write, as it runs or gives way.
    pub(super) fn flushed(&mut self, id: RequestId, outcome: Outcome, timed: bool) {
        self.staging.staged -= 1;
        self.send(id, false, outcome, None, timed);
    }

    /// How many writes are staged, across the graph.
    pub(crate) fn staged(&self) -> usize {
        self.staging.staged
    }

    /// Notes that an edit due at `now` waits to install, from the first
    /// such sample: an edit held behind ones installing now (past the
    /// installs a block takes) waits from when the first did.
    pub(crate) fn edit_held(&mut self, now: u64) {
        let first = self.staging.since.unwrap_or(now);
        self.staging.held.get_or_insert(first);
    }

    /// As the edit installs: until [`Self::weighed`], the requests queued
    /// behind it are weighed as if it had installed when first due, against
    /// the writes standing since ([`super::contest`]). Only the first edit
    /// to install was held; one installing behind it keeps that sample.
    pub(crate) fn edit_installs(&mut self) {
        if let Some(held) = self.staging.held.take() {
            self.staging.since = Some(held);
        }
    }

    /// Ends what [`Self::edit_installs`] began, once those requests applied.
    pub(crate) fn weighed(&mut self) {
        self.staging.since = None;
    }

    /// The first sample whose standing writes one applying at `at` is
    /// weighed against: `at`, or when an edit installing now was first due.
    pub(super) fn weighed_since(&self, at: u64) -> u64 {
        self.staging.since.unwrap_or(at).min(at)
    }
}
