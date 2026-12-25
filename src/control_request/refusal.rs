//! What a person or an agent is told of a request that was refused.

use super::Refusal;

/// What was refused, where the words differ.
#[derive(Clone, Copy)]
pub(crate) enum Refused {
    /// A control write.
    Write,
    /// A timed structural edit.
    Edit,
}

/// Why `what` was refused, for its reply or its settled event.
pub(crate) fn refusal_reason(what: Refused, refusal: Refusal) -> String {
    use Refused::{Edit, Write};
    let reason = match (refusal, what) {
        (Refusal::TargetGone, Write) => "its module was removed or rebuilt before it applied",
        (Refusal::TargetGone, Edit) => "the graph changed before it landed",
        (Refusal::PendingFull, _) => "the audio thread had no room for it",
        (Refusal::Unsupported, Write) => "its module does not take that write for this control",
        (Refusal::Unsupported, Edit) => "the audio thread does not take that edit",
        (Refusal::Invalid, Write) => "its value is not one the control holds",
        (Refusal::Invalid, Edit) => "it was timed on a beat that never comes",
        (Refusal::Expired, Write) => "its ttl ran out before it applied",
        (Refusal::Expired, Edit) => "its ttl passed before its time came",
        (Refusal::NoClock, _) => "it was timed by wall clock, and there is none",
        (Refusal::NoTimeline, _) => "it was timed in beats on a module that is not a clock",
        (Refusal::TimelineGone, Write) => "its clock was removed or rebuilt before it applied",
        (Refusal::TimelineGone, Edit) => "its clock was removed or rebuilt before it landed",
        (Refusal::SourceGone, _) => "a module its condition reads was removed or rebuilt",
        (Refusal::ChainBroken, _) => "the request it waited on did not apply",
        (Refusal::Stopped, _) => "the invention it was queued on stopped, or its audio failed",
    };
    reason.to_string()
}

/// What a write to control `key` that its module refused at once is told.
pub(crate) fn control_refused(key: &str, refusal: Refusal) -> String {
    match refusal {
        Refusal::Invalid => format!("Control '{key}' cannot hold that value"),
        _ => {
            let reason = refusal_reason(Refused::Write, refusal);
            format!("Control '{key}' was not applied: {reason}")
        }
    }
}

#[cfg(test)]
#[test]
fn every_refusal_is_told_in_words() {
    let refusals = [
        Refusal::TargetGone,
        Refusal::PendingFull,
        Refusal::Unsupported,
        Refusal::Invalid,
        Refusal::Expired,
        Refusal::NoClock,
        Refusal::NoTimeline,
        Refusal::TimelineGone,
        Refusal::SourceGone,
        Refusal::ChainBroken,
        Refusal::Stopped,
    ];
    for refusal in refusals {
        let name = format!("{refusal:?}");
        for said in [
            refusal_reason(Refused::Write, refusal),
            refusal_reason(Refused::Edit, refusal),
            control_refused("level", refusal),
        ] {
            assert!(said.contains(' '), "{refusal:?}: {said:?}");
            assert!(!said.contains(&name), "{said:?}");
        }
    }
}
