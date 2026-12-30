//! Structured RPC errors.

use super::{ControlWriteRefusal, EditFailure, RevisionConflict};
use crate::GraphCommandError;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// Why a request failed: a code to act on and a message to show.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct RpcError {
    pub code: RpcErrorCode,
    pub message: String,
    /// Present only on [`RpcErrorCode::RevisionConflict`]: the compact
    /// structured body a client needs to re-read and rebase. Boxed as
    /// `edit` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<Box<RevisionConflict>>,
    /// Present only on [`RpcErrorCode::InvalidEdit`]: which edit of an
    /// `ApplyEdits` batch was refused, and why. Boxed to keep `RpcError`
    /// small on the `Ok` path of every fallible RPC call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<Box<EditFailure>>,
    /// Present only on [`RpcErrorCode::InvalidControlWrite`]: which write
    /// of a control batch was refused, and why. Boxed as `edit` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<Box<ControlWriteRefusal>>,
    /// Fields a host gives with a refusal of its own, beyond the message,
    /// for its client to pass on as they are (what it refused, each with a
    /// code, say). Core sets none. Boxed as `edit` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<serde_json::Value>>,
}

impl RpcError {
    /// An error with no structured detail.
    pub fn new(code: RpcErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            conflict: None,
            edit: None,
            write: None,
            details: None,
        }
    }

    /// The refusal of a request this daemon or build cannot serve.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::Unsupported, message)
    }

    /// The refusal of a malformed or out-of-bounds request.
    pub(crate) fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(RpcErrorCode::InvalidRequest, message)
    }

    /// This refusal with `details`, the fields its host gives with it.
    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(Box::new(details));
        self
    }

    /// Builds the refusal for an unmet revision precondition. The caller must
    /// have mutated nothing.
    pub fn revision_conflict(conflict: RevisionConflict) -> Self {
        let message = conflict.describe();
        Self {
            conflict: Some(Box::new(conflict)),
            ..Self::new(RpcErrorCode::RevisionConflict, message)
        }
    }

    /// Builds the refusal for one edit of an `ApplyEdits` batch. The caller
    /// must have changed nothing: the whole batch is refused.
    pub fn invalid_edit(failure: EditFailure) -> Self {
        let message = format!(
            "edit {} ({}) refused: {}; nothing was applied",
            failure.index, failure.op, failure.message
        );
        Self {
            edit: Some(Box::new(failure)),
            ..Self::new(RpcErrorCode::InvalidEdit, message)
        }
    }

    /// Builds the refusal for one write of a control batch. The caller must
    /// have written nothing: the whole batch is refused.
    pub fn invalid_control_write(refusal: ControlWriteRefusal) -> Self {
        let message = format!(
            "write {} ({}.{}) refused: {}; nothing was applied",
            refusal.index, refusal.module_id, refusal.key, refusal.message
        );
        Self {
            write: Some(Box::new(refusal)),
            ..Self::new(RpcErrorCode::InvalidControlWrite, message)
        }
    }
}

/// `text` as JSON, or a refusal that names `what` it should be.
pub(super) fn parse_json<T: DeserializeOwned>(what: &str, text: &str) -> Result<T, RpcError> {
    serde_json::from_str(text)
        .map_err(|error| RpcError::invalid_request(format!("invalid {what} JSON: {error}")))
}

/// What kind of failure an [`RpcError`] is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RpcErrorCode {
    /// The request is malformed, exceeds an input limit, or asks for a cable
    /// that is already there.
    InvalidRequest,
    /// The response would exceed its documented size bound.
    ResponseTooLarge,
    /// The client speaks another [`RPC_SCHEMA_VERSION`](super::RPC_SCHEMA_VERSION).
    IncompatibleSchemaVersion,
    /// The request's `expected_revision` did not match the daemon's current
    /// revision. Nothing was mutated; the error carries a
    /// [`RevisionConflict`] describing both sides.
    RevisionConflict,
    /// A retried ticketed command whose original is older than the daemon's
    /// recovery ledger remembers. Nothing ran; the original may or may not
    /// have applied, so re-read state before editing again.
    MutationExpired,
    /// One edit of an `ApplyEdits` batch was refused, so the whole batch was.
    /// Nothing changed; the error carries an [`EditFailure`] naming the edit
    /// and the reason.
    InvalidEdit,
    /// One write of a `SetControl` or `SetControls` batch was refused, so
    /// the whole batch was. Nothing was written; the error carries a
    /// [`ControlWriteRefusal`] naming the write and the reason.
    InvalidControlWrite,
    /// The audio thread is gone, so the change could not reach it.
    AudioThreadStopped,
    /// No module of that type is registered.
    UnknownModuleType,
    /// The module type refused its config, or failed to build.
    ModuleBuildFailed,
    /// No module has that id.
    UnknownModule,
    /// The module has no port of that name.
    InvalidPort,
    /// The control does not exist, or refused the value.
    ControlError,
    /// This daemon or build cannot serve the request.
    Unsupported,
    /// The daemon could not save its session. The music and the live state
    /// are unaffected; the daemon keeps retrying.
    SessionPersistFailed,
    /// The daemon failed for a reason that is not the request's fault.
    Internal,
}

impl From<GraphCommandError> for RpcError {
    fn from(error: GraphCommandError) -> Self {
        let code = match error {
            GraphCommandError::AudioThreadStopped => RpcErrorCode::AudioThreadStopped,
            GraphCommandError::UnknownModuleType(_) => RpcErrorCode::UnknownModuleType,
            GraphCommandError::ModuleBuildFailed(_) => RpcErrorCode::ModuleBuildFailed,
            GraphCommandError::UnknownModule(_) => RpcErrorCode::UnknownModule,
            GraphCommandError::InvalidPort(_) => RpcErrorCode::InvalidPort,
            GraphCommandError::AlreadyConnected(_) => RpcErrorCode::InvalidRequest,
            GraphCommandError::ControlError(_) | GraphCommandError::Paused(_) => {
                RpcErrorCode::ControlError
            }
            // Nothing was applied; the messages say why.
            GraphCommandError::QueueFull | GraphCommandError::TopologyMoved => {
                RpcErrorCode::Internal
            }
        };
        Self::new(code, error.to_string())
    }
}
