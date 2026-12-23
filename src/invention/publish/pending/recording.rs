//! What the session's request log records of a write or a timed edit as it
//! settles (see [`crate::invention::request_log`]).

use super::{applied, PendingWrite};
use crate::control_request::{Outcome, Source};
use crate::invention::request_log::{
    LoggedBeat, LoggedEdit, LoggedRequest, LoggedValue, LoggedWhen, Recorder,
};
use crate::ControlValue;

impl Recorder {
    /// Records `write` when `outcome` applied it, or the clock it `latched`
    /// on its beat when it did not, or counts it lost when the write is no
    /// longer remembered.
    pub(super) fn write_settled(
        &mut self,
        write: Option<PendingWrite>,
        outcome: Outcome,
        latched: Option<u64>,
    ) {
        let (sample, due) = match outcome {
            Outcome::Applied { at } => (at, None),
            Outcome::AppliedLate { at, due } => (at, Some(due)),
            Outcome::Superseded | Outcome::Overridden | Outcome::Refused(_) => {
                let Some(at) = latched else {
                    return;
                };
                match write.as_ref().and_then(|write| write.beat.as_ref()) {
                    // A repeat may have lost more beats than it reports:
                    // the log cannot say where it latched.
                    Some(LoggedBeat::Grid { repeat: true, .. }) => self.unlogged(),
                    Some(beat) => self.latched(at, beat.clock()),
                    None => self.lost(1),
                }
                return;
            }
        };
        let Some(write) = write else {
            self.lost(1);
            return;
        };
        let value = match (write.raw, write.value) {
            _ if write.source == Source::Automation => None,
            (Some(raw), _) => Some(raw.into()),
            // A payload, as its control reads it back: the text its codec
            // made canonical, which a replay writes again.
            (None, ControlValue::String(text)) => Some(LoggedValue::Text(text)),
            (None, _) => None,
        };
        let Some(value) = value else {
            self.unlogged();
            return;
        };
        self.applied(LoggedRequest {
            sample,
            module_id: write.module_id,
            key: write.key,
            value,
            due,
            beat: write.beat,
        });
    }

    /// Records a timed `edit` settled as `outcome` says, with the clock it
    /// `latched` when refused on its beat. One the log cannot replay
    /// (`None`) counts as a commit, if it landed or latched a clock.
    pub(super) fn edit_settled(
        &mut self,
        edit: Option<LoggedEdit>,
        outcome: Outcome,
        latched: Option<u64>,
    ) {
        match edit {
            Some(edit) => {
                if let (Some(at), LoggedWhen::Beat { beat }) = (latched, &edit.when) {
                    self.latched(at, beat.clock());
                }
                self.timed_edit(edit.settled(outcome));
            }
            None if applied(outcome) || latched.is_some() => self.edited(),
            None => {}
        }
    }
}
