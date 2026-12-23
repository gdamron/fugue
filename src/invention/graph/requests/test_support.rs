//! Request drains and hooks for tests that link a graph by hand.

use std::sync::Arc;

use super::RequestDrain;
use crate::control_request::{
    outcome_channel, request_channel, ControlIndex, Refusal, RequestSender, RequestValue, RtValue,
};
use crate::invention::graph::SignalGraph;
use crate::payload::{RetireQueue, Retirer};

/// Applies a request's value in tests (see [`SignalGraph::request_hook`]),
/// under [`PendingStore::apply_due`](crate::control_request::PendingStore::apply_due)'s contract.
pub(crate) type RequestHook =
    fn(&mut SignalGraph, usize, ControlIndex, RequestValue, &mut Retirer) -> Result<(), Refusal>;

/// Gives an offline render's `graph` a request drain no request reaches,
/// built as `link_requests` builds one: it plays the modules' tables as
/// a live graph's drain does (see `super::beats`), so a render plays them
/// as live playback does. Allocates: control thread. A test fixture: a
/// render's drain takes timed writes too (see `super::offline_timed`).
pub(crate) fn offline_requests(graph: &mut SignalGraph) {
    let (sender, requests) = request_channel(1, Arc::clone(&graph.transport));
    let (slots, reserved) = (sender.watch_slots(), sender.reserved_queued());
    let (outcomes, _) = outcome_channel(1);
    let retirer = Retirer::new(RetireQueue::with_capacity(1), 1);
    graph.requests = Some(RequestDrain::new(
        requests,
        1,
        1,
        1,
        retirer,
        outcomes,
        Default::default(),
        slots,
        reserved,
    ));
    graph.tables_stale = true;
}

/// Gives `graph` a request drain for `capacity` requests, as
/// `Publisher::link` does, and returns the sender edits and requests go
/// through: for tests that link a graph by hand.
pub(crate) fn link_requests(graph: &mut SignalGraph, capacity: usize) -> RequestSender {
    let (sender, requests) = request_channel(capacity, Arc::clone(&graph.transport));
    let (slots, reserved) = (sender.watch_slots(), sender.reserved_queued());
    let (outcomes, _) = outcome_channel(capacity);
    let retirer = Retirer::new(RetireQueue::with_capacity(capacity), capacity);
    graph.requests = Some(RequestDrain::new(
        requests,
        capacity,
        capacity,
        capacity,
        retirer,
        outcomes,
        Default::default(),
        slots,
        reserved,
    ));
    graph.tables_stale = true;
    sender
}

impl SignalGraph {
    /// A [`RequestHook`] applying an `F32` request as an input write, with
    /// the control index as the input port's index.
    pub(crate) fn request_as_input_write(
        &mut self,
        module_idx: usize,
        control: ControlIndex,
        value: RequestValue,
        retirer: &mut Retirer,
    ) -> Result<(), Refusal> {
        let value = match value {
            RequestValue::Value(RtValue::F32(value)) => value,
            RequestValue::Value(_) => return Err(Refusal::Unsupported),
            RequestValue::Payload(payload) | RequestValue::Edit(payload) => {
                retirer.retire(payload);
                return Err(Refusal::Unsupported);
            }
        };
        self.apply_input(module_idx, usize::from(control.0), value);
        Ok(())
    }
}
