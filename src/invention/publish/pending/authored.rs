//! The authored writes the pending log holds for the retained document:
//! those waiting to apply, and those applied and not yet recorded.

use std::path::PathBuf;

use super::PendingLog;
use crate::control_request::RequestId;
use crate::invention::piece_controls::OwnMove;
use crate::ControlValue;

/// An authored write as the retained document records it once it applies:
/// the value as written (coerced to its control's kind, an asset path as
/// written) and the invention file a relative asset path was resolved
/// against, which the document may no longer be by then.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Authoring {
    pub(crate) value: ControlValue,
    pub(crate) origin: Option<PathBuf>,
    /// The timed edit the write is safe from (see `declared::Queued`),
    /// whose document does not replace it.
    pub(crate) safe: Option<RequestId>,
    /// Controls of its module a commit wrote while it waited, one of the
    /// two replacing the other, with the values the commit recorded: they
    /// applied after it, so they are recorded again after it is.
    pub(crate) then: Vec<(String, ControlValue)>,
    /// What is left to record of a write to a control of the piece's own
    /// that waited as a commit was made; `None` for all of it.
    pub(crate) own: Option<OwnMove>,
    /// A timed write: ordered against a commit by when it applies, not by
    /// a fence (see `publish::timed_write`).
    pub(crate) timed: bool,
    /// A timed edit's own write, which its document holds already: recorded
    /// again only once a write since has changed what the document holds
    /// (see `publish::timed_chain`).
    pub(crate) chained: bool,
}

impl Authoring {
    /// Whether timed edit `edit`, being adopted, leaves the write alone: it
    /// was kept over the edit's own, or made once the edit had landed.
    pub(crate) fn safe_from(&self, edit: Option<RequestId>) -> bool {
        edit.is_some() && self.safe == edit
    }

    /// Whether a commit, `adopting` that timed edit if any, orders the
    /// write against its own by a fence (see `authored::Fence`).
    pub(crate) fn fenced(&self, adopting: Option<RequestId>) -> bool {
        !self.timed && !self.safe_from(adopting)
    }
}

/// What the retained document takes from the outcomes, in the order the
/// audio thread reported them (see `LiveGraph::catch_up`).
#[derive(Debug)]
pub(crate) enum DocumentStep {
    /// An authored write applied, to be recorded.
    Authored {
        module_id: String,
        key: String,
        authoring: Authoring,
    },
    /// A timed edit settled, to be adopted first if it landed: an
    /// authored write applied after it applied to the graph it built.
    Timed,
}

impl DocumentStep {
    /// The authored write to record: its module, control and value.
    pub(crate) fn authored(&self) -> Option<(&str, &str, &Authoring)> {
        match self {
            Self::Authored {
                module_id,
                key,
                authoring,
            } => Some((module_id, key, authoring)),
            Self::Timed => None,
        }
    }

    /// [`Self::authored`], to change what is recorded.
    pub(crate) fn authored_mut(&mut self) -> Option<(&str, &str, &mut Authoring)> {
        match self {
            Self::Authored {
                module_id,
                key,
                authoring,
            } => Some((module_id, key, authoring)),
            Self::Timed => None,
        }
    }
}

impl PendingLog {
    /// Each authored write not yet recorded, waiting to apply or applied:
    /// its module, control and value.
    pub(crate) fn authored_writes(&self) -> impl Iterator<Item = (&str, &str, &Authoring)> {
        let waiting = self.writes.iter().filter_map(|(_, write)| {
            let authoring = write.authored.as_ref()?;
            Some((write.module_id.as_str(), write.key.as_str(), authoring))
        });
        waiting.chain(self.steps.iter().filter_map(DocumentStep::authored))
    }

    /// [`Self::authored_writes`], to change what is recorded.
    pub(crate) fn authored_writes_mut(
        &mut self,
    ) -> impl Iterator<Item = (&str, &str, &mut Authoring)> {
        let waiting = self.writes.iter_mut().filter_map(|(_, write)| {
            let authoring = write.authored.as_mut()?;
            Some((write.module_id.as_str(), write.key.as_str(), authoring))
        });
        waiting.chain(self.steps.iter_mut().filter_map(DocumentStep::authored_mut))
    }

    /// Leaves each authored write for which `replaced` holds unrecorded,
    /// when it applies or though it has.
    pub(crate) fn forget_authored(&mut self, replaced: impl Fn(&str, &str, &Authoring) -> bool) {
        for (_, write) in &mut self.writes {
            write.authored = (write.authored.take())
                .filter(|authoring| !replaced(&write.module_id, &write.key, authoring));
        }
        self.steps
            .retain(|step| !(step.authored()).is_some_and(|(m, k, a)| replaced(m, k, a)));
    }

    /// Whether an authored write waits to apply, or applied and is not yet
    /// recorded. A timed one waiting is not counted: it may wait long, and
    /// is recorded as it applies, after what is read now.
    pub(crate) fn authoring(&self) -> bool {
        !self.steps.is_empty()
            || (self.writes.iter())
                .any(|(_, write)| write.authored.as_ref().is_some_and(|a| !a.timed))
    }

    /// The controls (module, control) of the timed authored writes waiting,
    /// or applied and not yet recorded.
    pub(crate) fn timed_authored(&self) -> Vec<(String, String)> {
        let timed = self
            .authored_writes()
            .filter(|(_, _, authoring)| authoring.timed);
        timed
            .map(|(module_id, key, _)| (module_id.to_string(), key.to_string()))
            .collect()
    }
}
