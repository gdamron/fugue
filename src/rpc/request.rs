//! Client request envelopes and the commands a daemon accepts.

use super::{
    ControlTiming, ControlWriteIntent, DescribeModuleQuery, DiffQuery, EditTiming, InspectionQuery,
    ModuleTypeQuery, MutationReply, MutationTicket, PackageInstallRequest, PendingDetail,
    PendingSource, RpcSubscriptionTopic, RuntimeRevision, SnapshotDelivery, StructuralEdit,
    RPC_SCHEMA_VERSION,
};
use crate::{ControlValue, Invention};
use serde::{Deserialize, Serialize};

/// Default for [`RpcCommand::LoadInvention::frozen`]: lockfile validation on.
fn default_frozen() -> bool {
    true
}

/// A client request envelope.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct RpcRequest {
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Optional precondition: apply this request only while the daemon is at
    /// exactly this revision (see [`RevisionTracker::check`]).
    ///
    /// Omitting it makes the call **unconditional** — the documented behavior
    /// for every client that predates revisions, and for a caller that
    /// deliberately means "apply regardless". A mismatch is refused with
    /// [`RpcErrorCode::RevisionConflict`] and nothing is mutated.
    ///
    /// [`RevisionTracker::check`]: super::RevisionTracker::check
    /// [`RpcErrorCode::RevisionConflict`]: super::RpcErrorCode::RevisionConflict
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<RuntimeRevision>,
    /// Optional recovery identity for an authoring command, reused unchanged
    /// when the command is retried after a lost response (see
    /// [`MutationLedger`]). A retry carrying it is answered with the
    /// original outcome instead of running again.
    ///
    /// [`MutationLedger`]: super::MutationLedger
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutation: Option<MutationTicket>,
    /// How a mutating command should be acknowledged: a full snapshot (the
    /// default, and what an omitted field means) or a compact
    /// [`MutationReceipt`]. Set it only on a command for which
    /// [`RpcCommand::replies_with_snapshot`] holds: other commands answer with
    /// their own payload, and an older daemon may refuse the field on them.
    ///
    /// [`MutationReceipt`]: super::MutationReceipt
    #[serde(default, skip_serializing_if = "MutationReply::is_snapshot")]
    pub reply: MutationReply,
    #[serde(flatten)]
    pub payload: RpcRequestPayload,
}

impl RpcRequest {
    /// An unconditional request to run `command`.
    pub fn new(command: RpcCommand) -> Self {
        Self {
            schema_version: RPC_SCHEMA_VERSION,
            request_id: None,
            expected_revision: None,
            mutation: None,
            reply: MutationReply::Snapshot,
            payload: RpcRequestPayload::Command(command),
        }
    }

    /// Sets the id the response echoes.
    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    /// Requires the daemon to be at `revision` for this request to apply.
    pub fn expecting(mut self, revision: RuntimeRevision) -> Self {
        self.expected_revision = Some(revision);
        self
    }

    /// Attaches the recovery ticket this command keeps across retries.
    pub fn with_mutation(mut self, ticket: MutationTicket) -> Self {
        self.mutation = Some(ticket);
        self
    }

    /// Asks for this mutation to be acknowledged in the given shape.
    pub fn with_reply(mut self, reply: MutationReply) -> Self {
        self.reply = reply;
        self
    }
}

/// Top-level client request payloads.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RpcRequestPayload {
    /// Run a command.
    Command(RpcCommand),
    /// Stream events of these topics over this connection as they happen.
    Subscribe { topics: Vec<RpcSubscriptionTopic> },
    /// Read the whole runtime state. The reply, like every reply, carries the
    /// current revision.
    GetSnapshot,
    /// Poll the daemon's bounded event log for events newer than `after` (the
    /// `latest_seq` from a previous poll; `None` or `0` returns everything
    /// still retained). A request/response alternative to `Subscribe` for
    /// clients that cannot hold a streaming socket open — notably MCP. See
    /// [`EventPage`](super::EventPage) for what a missed event looks like.
    PollEvents {
        #[serde(default)]
        after: Option<u64>,
    },
    /// Read the notes `module_id` started or ended after `after` (the
    /// `latest_seq` from a previous poll; `None` or `0` returns every note
    /// still retained), and its playhead. See [`NotePage`](super::NotePage).
    PollNotes {
        module_id: String,
        #[serde(default)]
        after: Option<u64>,
    },
    /// Read the latest sampled output levels. High-rate `MeterLevel` events are
    /// broadcast to streaming subscribers only (never the event log), so a
    /// poll-only client — notably MCP — reads current levels here instead of
    /// draining them from the event stream.
    GetMeters,
    /// Connect-time handshake: asks the daemon to report its
    /// [`DaemonIdentity`] so the client can confirm it reached a compatible
    /// daemon before driving it. Answered regardless of the request's
    /// `schema_version` so a client can diagnose a schema gap rather than get
    /// an opaque rejection.
    ///
    /// [`DaemonIdentity`]: super::DaemonIdentity
    Hello,
    /// Report what the person selected in a view, or that the view let go.
    /// Sets the session's focus, which [`RpcRequestPayload::GetFocus`] reads
    /// back. Pointing never changes the music, so it is no command: it moves
    /// no revision and is not saved with the session.
    SetFocus(super::FocusIntent),
    /// Read what the person last pointed at, on any surface.
    GetFocus,
    /// Open a live scope on a module's output (see
    /// [`ScopeInfo`](super::ScopeInfo)). Watching changes nothing anyone
    /// hears, so it is no command: it moves no revision and is not saved.
    OpenScope(super::OpenScope),
    /// Read a polled scope's bins since the last read, as one
    /// [`ScopeFrame`](super::ScopeFrame).
    ReadScope { scope_id: String },
    /// Close a scope and the tap it reads. Closing one already closed is
    /// not an error.
    CloseScope { scope_id: String },
    /// Read the latest [`StatusSummary`](super::StatusSummary), which a
    /// daemon refreshes about once a second.
    GetSummary,
    /// Pin or unpin controls in the session's pinned set, which
    /// [`RpcRequestPayload::GetPins`] reads back. Pins change no music, so
    /// this moves no revision; the daemon saves them with the session.
    EditPins(super::PinEdit),
    /// Read the session's pinned controls with their values.
    GetPins,
    /// Read the latest structural edit's [`GraphChange`](super::GraphChange),
    /// which a `GraphChanged` event also announced.
    GetGraphChange,
}

/// A single control write in a [`RpcCommand::SetControls`] batch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ControlWrite {
    pub module_id: String,
    pub key: String,
    // Read as written: a number an f32 would misread stays text, for a
    // whole-number control's declaration (see `exact_number`).
    #[serde(deserialize_with = "crate::traits::exact_number::deserialize")]
    pub value: ControlValue,
    /// Whether this write sets the module's new starting state or is a live
    /// gesture. Defaults to [`ControlWriteIntent::Author`] for wire
    /// back-compatibility with clients that omit it.
    #[serde(default)]
    pub intent: ControlWriteIntent,
    /// Who makes the write; a user when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RequestSource>,
    /// Its rank among writes of its tier to the same control at the same
    /// sample: the higher wins. 0 when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i16>,
    /// When it applies, if not as soon as the audio thread takes it (see
    /// [`ControlTiming`]).
    #[serde(flatten)]
    pub timing: ControlTiming,
}

/// Who makes a control write over the wire, which pending requests list
/// it under. A user's and an agent's writes rank alike, above a script's
/// and automation's; [`ControlWrite::priority`] orders them. A front door
/// names its own: an agent's tools tag every write `agent`, and only
/// surfaces a person drives tag theirs `user`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RequestSource {
    /// A person, through a surface they drive.
    #[default]
    User,
    /// An agent, through its tools.
    Agent,
}

impl ControlWrite {
    /// An authoring write: the value becomes the module's new starting state.
    pub fn new(module_id: impl Into<String>, key: impl Into<String>, value: ControlValue) -> Self {
        Self {
            module_id: module_id.into(),
            key: key.into(),
            value,
            intent: ControlWriteIntent::Author,
            source: None,
            priority: None,
            timing: Default::default(),
        }
    }

    /// A live performance gesture: applied and announced, but not recorded in
    /// the retained document and not an authoring change.
    pub fn performed(
        module_id: impl Into<String>,
        key: impl Into<String>,
        value: ControlValue,
    ) -> Self {
        Self {
            intent: ControlWriteIntent::Perform,
            ..Self::new(module_id, key, value)
        }
    }
}

/// Commands accepted by the runtime daemon.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum RpcCommand {
    /// Load a piece and start playing it, in place of any already playing.
    LoadInvention {
        invention: Box<Invention>,
        /// Base path for resolving the document's relative development and
        /// asset references. `Invention::source_path` does not cross the wire,
        /// so file-loaded documents pass their path here (as `ReloadInvention`
        /// does). `None` for inline documents with no relative references.
        #[serde(default)]
        source_path: Option<String>,
        /// Whether `invention` is the file at `source_path` as the client
        /// read it, rather than a document authored inline that only
        /// resolves its relative references from there. A frozen daemon
        /// then reads the file itself, under its lockfile, and loads what
        /// it read: the client's read was not governed, and a document
        /// lying in a package the lockfile locks loads only as the locked,
        /// verified bytes.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        read_source: bool,
        /// When true (the default), the daemon validates `fugue.lock.json`
        /// integrity before loading and refuses on a mismatch. Defaulted for
        /// wire back-compatibility with clients that omit it.
        #[serde(default = "default_frozen")]
        frozen: bool,
        /// When true, the daemon stops (unloads) the invention once a
        /// one-shot playthrough ends. Defaulted for wire back-compat.
        #[serde(default)]
        stop_on_end: bool,
        /// Module whose `ended` control is authoritative for `stop_on_end`;
        /// `None` watches every module exposing one (any true wins).
        #[serde(default)]
        end_source: Option<String>,
    },
    /// Stop the piece and let go of it; [`RpcCommand::PauseInvention`] keeps it.
    UnloadInvention,
    /// Pause the loaded piece without unloading it: its output fades to
    /// silence over 10 ms and it holds where it stands, clocks, module
    /// state, control values and waiting requests kept, until a
    /// [`RpcCommand::ResumeInvention`]. Writes and edits made meanwhile
    /// apply, and are heard on resume, but for a note played by hand (a
    /// `note_player`'s or `sample_instrument`'s `note_on`, a `sample_kit`'s
    /// `play`) with no time of its own, which is refused. Pausing a paused
    /// piece changes nothing.
    PauseInvention,
    /// Resume a paused piece from where it held, fading in over 10 ms.
    /// Resuming a playing piece changes nothing.
    ResumeInvention,
    /// Write one control of a running module.
    SetControl {
        module_id: String,
        key: String,
        #[serde(deserialize_with = "crate::traits::exact_number::deserialize")]
        value: ControlValue,
        /// Whether this write sets the module's new starting state (recorded
        /// in the retained document, advances the revision) or is a live
        /// performance gesture (applied and announced only). Defaults to
        /// [`ControlWriteIntent::Author`] for wire back-compatibility.
        #[serde(default)]
        intent: ControlWriteIntent,
        /// Who makes the write (see [`ControlWrite::source`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<RequestSource>,
        /// Its rank within its tier (see [`ControlWrite::priority`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<i16>,
        /// When it applies (see [`ControlWrite::timing`]).
        #[serde(flatten)]
        timing: ControlTiming,
    },
    /// Apply several control writes in one round trip. The daemon applies them
    /// in order within a single command, so a multi-control conducting gesture
    /// lands together rather than smeared across separate requests, and all
    /// or none: the batch is checked whole first, timed writes and untimed
    /// alike, and a write the check refuses refuses the batch with nothing
    /// written ([`super::RpcErrorCode::InvalidControlWrite`], naming its
    /// index and reason). A number outside the range its control holds is
    /// written as the nearer limit and reported `clamped`. A write the check
    /// accepts can still fail as it is made (no room left to wait, a sample
    /// that cannot load, a note played in a paused piece); its entry is then
    /// `refused` with the reason, and the rest are made. Each write coerces and
    /// emits a `ControlChanged` event exactly as a single
    /// [`RpcCommand::SetControl`] would, which is a batch of one. A batch with
    /// an authored write advances the revision once; a refused one leaves it
    /// (see [`RpcCommand::advances_revision_after`]).
    SetControls { writes: Vec<ControlWrite> },
    /// Build a module and add it to the running graph. One already named
    /// `id` is replaced, and keeps the connections whose ports the new one
    /// also has.
    AddModule {
        id: String,
        module_type: String,
        #[serde(default)]
        config: serde_json::Value,
    },
    /// Remove a module and every connection to or from it. An `id` that
    /// names none is not an error.
    RemoveModule { id: String },
    /// Connect an output port to an input port, both of which must exist.
    /// Refused when they are connected already.
    Connect {
        from: String,
        from_port: String,
        to: String,
        to_port: String,
    },
    /// Remove one connection. One that does not exist is not an error.
    Disconnect {
        from: String,
        from_port: String,
        to: String,
        to_port: String,
    },
    /// Replace a module with a newly built one under the same `id`. Its
    /// connections are dropped unless `preserve_connections` is set, which
    /// keeps those whose ports the replacement also has.
    SwapModule {
        id: String,
        module_type: String,
        #[serde(default)]
        config: serde_json::Value,
        #[serde(default)]
        preserve_connections: bool,
        /// When the edit lands, if not at once (see [`EditTiming`]).
        #[serde(flatten)]
        timing: EditTiming,
    },
    /// Reload a full invention document into the running graph as a diff of
    /// runtime mutations, keeping the audio stream alive and preserving the
    /// state of modules the diff does not touch. Falls back to a clean
    /// rebuild when the diff cannot be applied; loads normally when nothing
    /// is running. An invalid document is rejected with playback continuing
    /// on the last good version.
    ReloadInvention {
        invention: Box<Invention>,
        /// Base path for resolving the document's relative development and
        /// asset references. `Invention::source_path` does not cross the
        /// wire, so file-loaded documents pass their path here.
        #[serde(default)]
        source_path: Option<String>,
        /// Whether `invention` is the file at `source_path` as the client
        /// read it, rather than a document authored inline that only
        /// resolves its relative references from there. A frozen daemon
        /// then reads the file itself, under its lockfile, and loads what
        /// it read: the client's read was not governed, and a document
        /// lying in a package the lockfile locks loads only as the locked,
        /// verified bytes.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        read_source: bool,
        /// When true (the default), the daemon validates `fugue.lock.json`
        /// integrity before reloading and refuses on a mismatch.
        #[serde(default = "default_frozen")]
        frozen: bool,
        /// When the edit lands, if not at once (see [`EditTiming`]).
        #[serde(flatten)]
        timing: EditTiming,
    },
    /// Apply an ordered batch of structural edits atomically: every edit
    /// lands, in one revision, or none does. Must carry a
    /// [`MutationTicket`]; see [`StructuralEdit`] for the ops and
    /// `docs/apply-edits.md` for the full contract. Whole-document
    /// [`RpcCommand::ReloadInvention`] remains the default structural path.
    ApplyEdits {
        edits: Vec<StructuralEdit>,
        /// When the edit lands, if not at once (see [`EditTiming`]).
        #[serde(flatten)]
        timing: EditTiming,
    },
    /// The status of a timed request: a swap, an edit batch or a reload
    /// sent with a `when`. Its later changes are also announced as
    /// `RequestChanged` events.
    GetRequest { id: String },
    /// The control writes submitted and not yet applied, oldest first,
    /// with how many each source has. Compact by default: the oldest
    /// [`super::COMPACT_PENDING_ITEMS`] and a count of the rest; `detail`
    /// `full` lists them all. `source` lists only that source's.
    ListPendingRequests {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<PendingSource>,
        #[serde(default)]
        detail: PendingDetail,
    },
    /// Inspect bounded authored selections with revision and source context.
    InspectInvention { query: InspectionQuery },
    /// What differs between the piece as last loaded or saved and the piece
    /// now, and which sounding values only performed a save would not keep
    /// (see [`super::DiffSource`]). Read-only.
    GetDiff {
        #[serde(default)]
        query: DiffQuery,
    },
    /// Retrieve the full retained authored snapshot.
    GetInvention { delivery: SnapshotDelivery },
    /// Read one development's definition as the piece loaded it (inline, by
    /// path or by ref): `path` names one the piece declares, then each one
    /// entered inside the one before. See docs/authored-inspection.md.
    GetDevelopment { path: Vec<String> },
    /// Write the daemon's retained declarative document — the authored
    /// invention updated by runtime mutations — to a file. Lossless:
    /// developments, assets, title/description, and the exposed
    /// inputs/outputs/controls sections are preserved, and control changes
    /// appear in module configs.
    SaveInvention {
        /// Destination file path. Clients should pass an absolute path; a
        /// relative path resolves against the daemon's working directory.
        path: String,
    },
    /// Install a package into the daemon's package cache. Answers
    /// [`RpcResponsePayload::PackageInstalled`] or `ContentError`.
    ///
    /// [`RpcResponsePayload::PackageInstalled`]: super::RpcResponsePayload::PackageInstalled
    InstallPackage(PackageInstallRequest),
    /// One bounded page of built-in and installed packages. Local only.
    ListPackages {
        #[serde(default)]
        query: super::PackageListQuery,
    },
    /// Discover available developments without registering or playing them.
    ListDevelopments {
        query: crate::pkg::content::ContentListQuery,
    },
    /// Inspect an exact reusable development and its authored aliases.
    DescribeDevelopment {
        query: crate::pkg::content::ContentDetailQuery,
    },
    /// Discover complete playable inventions without loading them.
    ListExamples {
        query: crate::pkg::content::ContentListQuery,
    },
    /// Inspect an exact playable invention without starting playback.
    DescribeExample {
        query: crate::pkg::content::ContentDetailQuery,
    },
    /// Resolve an exact daemon-local invention reference and start playback.
    LoadExample {
        query: crate::pkg::content::ContentDetailQuery,
        #[serde(default)]
        stop_on_end: bool,
        #[serde(default)]
        end_source: Option<String>,
    },
    /// Export the running session's log of applied control requests, each
    /// with the sample it applied at, for an offline render to replay.
    /// Answers [`RpcResponsePayload::RequestLog`].
    ///
    /// [`RpcResponsePayload::RequestLog`]: super::RpcResponsePayload::RequestLog
    ExportRequestLog {
        /// `Inline` (the default) for a log that fits a model's context,
        /// `File` for a full one, which may run to megabytes.
        #[serde(default)]
        delivery: Option<SnapshotDelivery>,
    },
    /// Discover registered types; defaults to a terse index.
    DescribeModuleTypes(ModuleTypeQuery),
    /// Inspect type defaults, supplied config, or an existing module instance.
    DescribeModule(DescribeModuleQuery),
    /// Read the current value of one control of a running module, answered
    /// as [`RpcResponsePayload::Control`]. A part reads as what it is of
    /// its whole now: a cell sequencer's `cells.3` is cell 3 of its bank,
    /// refused as a write to it would be when the bank holds no such cell.
    /// This is how a value a description leaves out for its size is read.
    ///
    /// [`RpcResponsePayload::Control`]: super::RpcResponsePayload::Control
    GetControl { module_id: String, key: String },
    /// Wait until every change the daemon has applied is saved to its session
    /// file, so it survives a daemon restart. A mutation's reply means the
    /// change is live; the daemon saves in the background shortly after, and
    /// this is how a client waits for disk. Answers
    /// [`RpcResponsePayload::SessionFlushed`], or
    /// [`RpcErrorCode::SessionPersistFailed`] when the save failed.
    ///
    /// `session_id` names the daemon session whose changes should be saved
    /// (see [`DaemonIdentity::session_id`]). A daemon with a different
    /// session refuses it as a [`ConflictReason::SessionReplaced`] revision
    /// conflict, so a flush resent after a restart never vouches for a
    /// restored session that lacks the original's last changes.
    ///
    /// [`RpcResponsePayload::SessionFlushed`]: super::RpcResponsePayload::SessionFlushed
    /// [`RpcErrorCode::SessionPersistFailed`]: super::RpcErrorCode::SessionPersistFailed
    /// [`DaemonIdentity::session_id`]: super::DaemonIdentity::session_id
    /// [`ConflictReason::SessionReplaced`]: super::ConflictReason::SessionReplaced
    FlushSession { session_id: String },
    /// Ask the shared daemon to save its session and shut down cleanly.
    ///
    /// Because a spawned shared daemon outlives the client that started it (so
    /// one client exiting never cuts another's audio), this is how a client
    /// deliberately stops it — there is no owning terminal to Ctrl+C when the
    /// daemon was spawned detached.
    Shutdown,
}
