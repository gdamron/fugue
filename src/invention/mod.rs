//! Invention system for building and running modular synthesis setups.
//!
//! An invention is a JSON document naming modules and the connections
//! between them. A builder turns one into a graph, which plays live on an
//! audio device or renders offline, and can be controlled and edited as it
//! plays.
//!
//! # Components
//!
//! - [`mod@format`] - the document; [`mod@file`] and [`save`] read and write it
//! - [`builder`] - builds and checks a document's modules and connections
//! - [`development`] - an invention used as a module inside another
//! - [`graph`] - the signal processing graph, rendered a block at a time in
//!   an order compiled from its connections
//! - [`runtime`] - live playback; [`render`] - offline rendering
//! - [`orchestration`] - the calls both answer; [`state`] - what they report
//! - [`reload`] - replacing the document under a playing graph
//! - [`request_log`] - what a session played, for an exact replay
//! - [`notes`], [`taps`], [`preview`] - what sounds, and what will
//! - [`score`] - a piece's written notes, apart from how they are played

pub(crate) mod audio_assets;
pub(crate) mod authored_document;
pub mod builder;
pub mod core_version;
pub(crate) mod declared;
pub mod development;
pub(crate) mod development_file;
pub mod directions;
pub(crate) mod edits;
pub mod file;
pub mod format;
pub mod graph;
pub mod handles;
pub mod keywords;
pub mod layout;
pub(crate) mod layout_overrides;
pub(crate) mod load_warnings;
mod main_clock;
#[cfg(test)]
pub(crate) mod manual_backend;
pub mod names;
#[cfg(test)]
mod narrowed_tests;
pub mod notes;
pub mod orchestration;
pub(crate) mod performed;
pub mod picture;
pub(crate) mod piece_controls;
pub mod preview;
pub(crate) mod publish;
pub mod reload;
pub mod render;
pub(crate) mod render_health;
pub mod request_log;
pub mod rpc_snapshot;
pub mod runtime;
pub mod save;
pub mod score;
pub(crate) mod seeding;
pub mod shown_controls;
pub(crate) mod staged_file;
pub mod state;
pub mod taps;
pub(crate) mod timelines;
pub(crate) mod write_rule;

pub use builder::InventionBuilder;
pub use core_version::CoreVersion;
pub use directions::{
    Direction, DirectionChange, MAX_DIRECTIONS, MAX_DIRECTION_BEATS, MAX_MEANS_CHARS,
};
pub use format::{
    AssetSpec, Connection, ControlRange, DevelopmentControl, DevelopmentInput, DevelopmentOutput,
    DevelopmentSpec, Invention, ModuleSpec, TimeSignature,
};
pub use graph::{feedback_chunks, set_feedback_chunks, MasterLevels, FEEDBACK_CHUNKS_ENV};
pub use handles::InventionHandles;
pub use keywords::{MAX_KEYWORDS, MAX_KEYWORD_CHARS};
pub use layout::{Layout, Position};
pub use names::MAX_MODULE_NAME_BYTES;
pub use notes::{
    NoteChange, NoteChanges, NoteHistory, NoteTime, PlayedNotes, Playhead, NOTES_PER_MODULE,
    NOTE_WORDS_LEN,
};
pub use orchestration::{OrchestrationRuntime, RuntimeController, RuntimeSnapshot};
pub use picture::{Picture, MAX_PICTURE_BYTES};
pub use piece_controls::PieceChange;
pub use preview::{NotePreview, DEFAULT_BARS, MAX_BARS, PREVIEW_SAMPLE_RATE};
pub use reload::{DevelopmentDefinitions, ReloadChange, ReloadError, ReloadReport, Reloaded};
pub use render::{
    AuthoredConfig, CodeModuleRuntimeInfo, OfflineLevels, RenderEditsReport, RenderEngine,
    ViewReading,
};
pub use render_health::{RenderHealthWatch, RenderReport};
pub use request_log::{
    LoggedBeat, LoggedConnection, LoggedEdit, LoggedEditOutcome, LoggedLatch, LoggedModule,
    LoggedRequest, LoggedSetting, LoggedValue, LoggedWhen, RequestLog, REQUEST_LOG_CAPACITY,
    TIMED_EDIT_LOG_CAPACITY,
};
pub use rpc_snapshot::ControlOverride;
pub use runtime::{ControlAcks, GraphCommandError, InventionRuntime, RunningInvention};
pub use score::{validate_score, Score, SCORE_SCHEMA_V1};
pub use shown_controls::{ControlMove, ShownControl, MAX_LABEL_CHARS};
pub use state::{RuntimeConnectionInfo, RuntimeModuleInfo, RuntimeState, RuntimeStatus};
pub use taps::{ChannelBins, OutputBins, OutputTap, MAX_OUTPUT_TAPS, MAX_TAP_BINS};
