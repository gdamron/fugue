//! What an edit that changes a graph's shape is checked for: the same
//! checks, in the same order, whatever holds the graph (see
//! [`EditedGraph`]).

use std::borrow::Cow;

use super::refusals::{
    already_connected, duplicate_module, no_input_port, no_output_port, not_connected,
    unknown_module, Refusal,
};

/// A graph as an edit batch has it so far: the document the daemon's batch
/// makes, or the change an offline render's batch makes in place.
pub(crate) trait EditedGraph {
    /// Whether it has a module `id`.
    fn has_module(&self, id: &str) -> bool;

    /// The output ports of module `id`, or its refusal as [`unknown_module`]
    /// when there is none.
    fn outputs(&self, id: &str) -> Result<Cow<'_, [String]>, Refusal>;

    /// The input ports of module `id`, refused as [`Self::outputs`] is.
    fn inputs(&self, id: &str) -> Result<Cow<'_, [String]>, Refusal>;

    /// Whether the output `from`, a module and its port, is connected to
    /// the input `to`.
    fn has_connection(&self, from: (&str, &str), to: (&str, &str)) -> bool;
}

/// Refuses to add a module as `id` where `graph` has one.
pub(crate) fn check_new(graph: &impl EditedGraph, id: &str) -> Result<(), Refusal> {
    match graph.has_module(id) {
        true => Err(duplicate_module(id)),
        false => Ok(()),
    }
}

/// Refuses an edit of module `id` where `graph` has none.
pub(crate) fn check_exists(graph: &impl EditedGraph, id: &str) -> Result<(), Refusal> {
    match graph.has_module(id) {
        true => Ok(()),
        false => Err(unknown_module(id)),
    }
}

/// Refuses to connect `from` to `to` unless both modules and ports exist and
/// the connection does not.
pub(crate) fn check_connect(
    graph: &impl EditedGraph,
    from: (&str, &str),
    to: (&str, &str),
) -> Result<(), Refusal> {
    let outputs = graph.outputs(from.0)?;
    if !outputs.iter().any(|port| port == from.1) {
        return Err(no_output_port(from.0, from.1, &outputs));
    }
    let inputs = graph.inputs(to.0)?;
    if !inputs.iter().any(|port| port == to.1) {
        return Err(no_input_port(to.0, to.1, &inputs));
    }
    match graph.has_connection(from, to) {
        true => Err(already_connected(from.0, from.1, to.0, to.1)),
        false => Ok(()),
    }
}

/// Refuses to disconnect `from` from `to` unless both modules exist and are
/// so connected.
pub(crate) fn check_disconnect(
    graph: &impl EditedGraph,
    from: (&str, &str),
    to: (&str, &str),
) -> Result<(), Refusal> {
    check_exists(graph, from.0)?;
    check_exists(graph, to.0)?;
    match graph.has_connection(from, to) {
        true => Ok(()),
        false => Err(not_connected(from.0, from.1, to.0, to.1)),
    }
}
