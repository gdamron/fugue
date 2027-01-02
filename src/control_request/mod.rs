//! Control requests: how every control write reaches the audio thread.
//!
//! A control write (from RPC, MCP agents, scripts or reload) becomes a
//! typed [`Request`] submitted through a [`RequestSender`] into one
//! bounded, allocation-free MPSC queue ([`bounded`](self::queue::bounded)).
//! The audio thread is the queue's only consumer and the only mutator of
//! module control state, and it reports what became of each request through
//! an outcome channel ([`outcome_channel_reserving`]). Modules declare their
//! controls in a [`ControlTable`], which control threads resolve keys and
//! coerce values against, apply them with
//! [`Module::apply`](crate::Module::apply) and publish what they hold to
//! [`ControlCells`] for read-back. Requests are
//! timed on the engine's sample transport ([`Transport`]): now, at a
//! sample, or some samples from submission, with an optional ttl.
//!
//! Every ordering argument lives in [`queue`] and [`EventCounter`],
//! and the `loom_tests` models check the shipped source files against loom's
//! atomics and cells (see `crate::sync`), so modules never need one.
//!
//! The drain that feeds the pending store lives with the graph, in
//! `invention::graph::requests`.
use crate::sync;

mod automation;
mod backlog;
#[cfg(test)]
mod catalog_tests;
mod cells;
mod chains;
mod condition;
mod conditions;
mod declare;
mod event;
mod hold;
mod local;
mod narrowed;
mod outcome;
mod pending;
mod queue;
mod ramps;
mod refusal;
mod request;
mod sender;
mod staged;
mod table;
mod target_map;
mod timeline;
mod transport;
mod watch;

pub(crate) use automation::{take_automation, Automation, EventReserve};
pub(crate) use backlog::{Held, BACKLOG_CAPACITY};
pub(crate) use cells::{apply_declared, apply_held, holds_state, ControlCells};
pub(crate) use condition::{Condition, Edge, Predicate, GATE_LEVEL};
pub(crate) use conditions::{
    ConditionHost, Conditions, WatchSlots, CONDITION_CAPACITY, CONDITION_ROOM, WAITING_RESERVE,
};
pub(crate) use declare::{
    choice, index_of, integer_domain, options, ControlContext, ControlDecl, ControlTable, DeclKind,
    PayloadCodec, Prepared, ValueReader, Writer,
};
pub(crate) use event::{EventCounter, EventCursor};
pub(crate) use hold::{admits_hold, kept_hold, take_hold, FrameScope, Rank, Standing};
pub(crate) use local::{local_controls, local_get, local_set};
#[cfg(test)]
pub(crate) use outcome::outcome_channel;
pub(crate) use outcome::{
    outcome_channel_reserving, Outcome, OutcomeReceiver, OutcomeSender, Outcomes, Refusal,
};
pub(crate) use pending::{expired, PendingStore};
pub(crate) use queue::QueueConsumer;
pub(crate) use ramps::{ramp_value, BeatRamp, Glide, Ramps};
#[cfg(test)]
pub(crate) use ramps::{RAMP_CAPACITY, TABLE_RAMP_LIMIT};
pub(crate) use refusal::{control_refused, refusal_reason, Refused};
pub(crate) use request::{
    BeatSpec, BeatTime, ControlIndex, ControlTarget, Intent, Request, RequestId, RequestValue,
    RtValue, Source, When,
};
pub(crate) use sender::{request_channel, QueueFull, RequestSender, ReservedQueued};
pub(crate) use staged::{
    contest, flush_staged, flush_staged_before, flush_watched, stage_write, stand, Applying, Before,
};
pub(crate) use table::{
    most_ramps, table_ramps, BeatTable, Counted, Player, TableEntry, TableTarget, TableValue,
};
pub(crate) use target_map::{MapScale, TargetMap};
pub(crate) use timeline::{first_sample_reaching, Timeline, BEFORE_START};
pub(crate) use transport::Transport;
#[cfg(test)]
pub(crate) use watch::CURSOR_CAPACITY;
pub(crate) use watch::{BeatHost, EdgeHost, Ports, RampRoom, StepClock, Watches};

#[cfg(test)]
mod loom_tests;
#[cfg(test)]
mod tests;
