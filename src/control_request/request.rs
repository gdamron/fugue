//! The typed control request.

use std::time::Instant;

use super::condition::Condition;
use crate::payload::Payload;

/// A real-time control value: `Copy` and small, so carrying, coalescing and
/// applying one never allocates or frees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RtValue {
    F32(f32),
    U32(u32),
    I32(i32),
    Bool(bool),
}

/// A control's position in its module's declared
/// [`ControlTable`](super::ControlTable).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ControlIndex(pub(crate) u16);

/// The control a request writes.
///
/// Resolved on a control thread against the publisher's mirror as of
/// `generation`, exactly like an
/// [`InputWrite`](crate::invention::graph::InputWrite): `module_idx` is the
/// module's position in that generation's module order, and the audio side
/// maps it across later generations the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ControlTarget {
    pub(crate) generation: u64,
    pub(crate) module_idx: usize,
    pub(crate) control: ControlIndex,
}

/// When a request applies, on the engine's sample transport (see
/// [`Transport`](super::Transport)).
///
/// This is the extension point for musical time: [`When::Beat`] places a
/// request on a clock's beats, [`When::Condition`] on what happens in
/// the running invention.
///
/// A request whose sample has already passed when the audio thread takes
/// it still applies, at the first segment start after it, and reports
/// [`Outcome::AppliedLate`](super::Outcome::AppliedLate), unless its `ttl`
/// has run out.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum When {
    /// At the start of the next block the audio thread drains.
    Now,
    /// At this value of the engine's sample counter
    /// (`SignalGraph::current_sample`).
    AtSample(u64),
    /// This many samples after the count published when the request is
    /// submitted ([`Transport::rendered`](super::Transport::rendered)).
    /// [`RequestSender::submit`](super::RequestSender::submit) resolves it
    /// to [`When::AtSample`].
    AfterSamples(u64),
    /// The sample heard at this wall-clock time, within the bound
    /// [`Transport::sample_at`](super::Transport::sample_at) documents.
    /// [`RequestSender::submit`](super::RequestSender::submit) resolves it
    /// to [`When::AtSample`], or, before the clock's first anchor, the audio
    /// thread does as it takes the request. Without a wall clock (offline
    /// render) it is refused ([`Refusal::NoClock`](super::Refusal::NoClock)).
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "built only by tests until the timed-write front doors exist"
        )
    )]
    AtTime(Instant),
    /// When a clock's beat position reaches a beat (see
    /// [`BeatTime`]): resolved as the clock plays, so a tempo change made
    /// while the request waits is honoured.
    Beat(BeatTime),
    /// When a condition on the running invention is met (see
    /// [`Condition`]): resolved as the graph computes what it reads, so it
    /// applies on the sample the condition is met at.
    Condition(Condition),
}

/// A beat on a clock's timeline (see
/// [`Timeline`](super::Timeline)): a condition on the clock's count of
/// beats begun and its phase within the beat, met at the first sample whose
/// position reaches the beat, the sample its `beat` gate rises on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BeatTime {
    /// The clock, as the module's position in the order of the request's
    /// target generation (mapped across generations with the target).
    /// Narrow, as are the spans below, so a [`Request`] (which every queue
    /// slot holds) stays small.
    pub(crate) clock: u32,
    pub(crate) spec: BeatSpec,
    /// A ramp: from the control's value at the beat, the request glides
    /// linearly to its value over this many beats of its clock (finite,
    /// positive), arriving exactly on the sample the clock reaches the
    /// end. Only a one-shot request writing a number may carry one (see
    /// [`Watches::check`](super::Watches::check)). It reports where it
    /// starts, then runs among the graph's ramps until it ends (see
    /// [`Ramps`](super::Ramps)). Here rather than on the request, it takes
    /// no room in a queue slot: a condition's is wider.
    pub(crate) ramp: Option<f32>,
}

/// Which beat a [`BeatTime`] waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BeatSpec {
    /// This many beats (finite, not negative) after the clock's position
    /// when the audio thread takes the request. Counted in beats begun, so
    /// a reset while it waits counts as reaching the next whole beat.
    After(f32),
    /// The next beat `t` past the clock's position with `t` congruent to
    /// `offset` modulo `every` (finite, positive): `offset` 0 is the next
    /// multiple of `every`. Measured from the clock's beat 0, so after a
    /// reset it follows the new beat 0. With `repeat` (`every` at least
    /// 1/64 beat), it applies its value again at every such beat until its
    /// ttl runs out or its target or clock goes away. It reports its first
    /// application only, as any request reports one outcome, and ends
    /// silently once it has applied.
    Grid {
        every: f32,
        offset: f32,
        repeat: bool,
    },
    /// The clock's next bar line past its position, as its meter places
    /// it (see [`Timeline::next_bar_line`](super::Timeline::next_bar_line)),
    /// even across a meter change it has not reached; on a clock without a
    /// meter, the next multiple of [`UNMETERED_BAR`] beats from beat 0.
    /// After a reset it follows the new bar 1.
    Bar,
}

/// The bar a [`BeatSpec::Bar`] counts on a clock without a meter, in beats.
pub(crate) const UNMETERED_BAR: f32 = 4.0;

/// Whether a write changes the composition or performs on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intent {
    /// The value becomes the invention's new starting state and is recorded
    /// when it is applied.
    Author,
    /// A live gesture: applied and announced, never recorded.
    Perform,
}

/// Who submitted a request.
///
/// Priority tiers order sources user = agent > script > automation; the
/// override rules that apply them live in `hold`, not this module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    User,
    Agent,
    // Scripts run in the host on wasm, so nothing there submits as `Script`;
    // the tier stays so ranks order the same on every target.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Script,
    Automation,
}

/// Identifies a submitted request in outcomes. Unique per
/// [`RequestSender`](super::RequestSender) channel; `0` means not yet
/// submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct RequestId(pub(crate) u64);

/// What a request writes.
///
/// Not `Copy` or `Clone`: a payload is moved, never duplicated. On the
/// audio side a payload leaves only by being kept by the module it applies
/// to or by being retired (see `crate::payload`), never by being dropped.
#[derive(Debug)]
pub(crate) enum RequestValue {
    Value(RtValue),
    /// A heavy value prepared on a control thread.
    Payload(Payload),
    /// A structural edit: a prepared graph publication, owned
    /// ([`Payload::owned`]). It targets the graph, not a control (see
    /// [`Request::edit`]).
    Edit(Payload),
}

impl RequestValue {
    /// Whether it carries a payload, which must be kept or retired, never
    /// dropped, on the audio side: a heavy value or an edit.
    pub(crate) fn is_payload(&self) -> bool {
        matches!(self, Self::Payload(_) | Self::Edit(_))
    }

    pub(crate) fn is_edit(&self) -> bool {
        matches!(self, Self::Edit(_))
    }
}

/// One control write on its way to the audio thread.
///
/// Not `Copy` or `Clone`, so its payload has exactly one owner.
#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) target: ControlTarget,
    pub(crate) value: RequestValue,
    pub(crate) when: When,
    pub(crate) intent: Intent,
    pub(crate) source: Source,
    /// Orders requests within a source's tier; higher wins.
    pub(crate) priority: i16,
    /// How many samples after the count published at submission the
    /// request may still apply; past that it is refused
    /// ([`Refusal::Expired`](super::Refusal::Expired)).
    /// [`RequestSender::submit`](super::RequestSender::submit) resolves it
    /// into [`Self::expires`] and clears it.
    pub(crate) ttl: Option<u64>,
    /// Whether it fires an event (its control is declared an event, see
    /// [`ControlDecl::event`](super::ControlDecl)): never coalesced with
    /// another request for the same control and sample.
    pub(crate) event: bool,
    /// Whether it may take the room kept for writes that end something
    /// sounding, a note off say (its control is declared so, see
    /// [`ControlDecl::reserved`](super::ControlDecl)): any free slot of a
    /// live queue, edits leaving it some of theirs, and in a full pending
    /// store the place of the latest-due request that is not reserved, so
    /// writes or edits filling either never shut it out, nor does an edit
    /// drain refuse it.
    pub(crate) reserved: bool,
    /// The last sample the request may apply at. Set from [`Self::ttl`] at
    /// submission; the audio thread reads only this.
    pub(crate) expires: Option<u64>,
    /// Assigned by [`RequestSender::submit`](super::RequestSender::submit).
    pub(crate) id: RequestId,
}

impl Request {
    /// A user's immediate, performed write at priority 0 with no ttl.
    pub(crate) fn new(target: ControlTarget, value: RequestValue) -> Self {
        Self {
            target,
            value,
            when: When::Now,
            intent: Intent::Perform,
            source: Source::User,
            priority: 0,
            ttl: None,
            event: false,
            reserved: false,
            expires: None,
            id: RequestId(0),
        }
    }

    /// Whether it writes a plain value: no event, payload or edit. One may
    /// replace another to the same control due with it.
    pub(crate) fn is_plain(&self) -> bool {
        !self.event && matches!(self.value, RequestValue::Value(_))
    }

    /// Whether it fires an event at its sample, applying after the values
    /// due there (see `PendingStore::apply_due`). An edit is ordered by
    /// receipt alone.
    pub(crate) fn fires(&self) -> bool {
        self.event && !matches!(self.value, RequestValue::Edit(_))
    }

    /// A structural edit replacing graph generation `generation` with the
    /// publication `edit` holds, at once. It shares the queue, and so one
    /// order, with control requests: those submitted before it apply to
    /// the graph it replaces, those after to the one it installs. Its
    /// target names only that generation; module and control are unused.
    /// It is never coalesced (see [`Self::event`]).
    pub(crate) fn edit(generation: u64, edit: Payload) -> Self {
        let target = ControlTarget {
            generation,
            module_idx: 0,
            control: ControlIndex(0),
        };
        Self {
            event: true,
            ..Self::new(target, RequestValue::Edit(edit))
        }
    }
}
