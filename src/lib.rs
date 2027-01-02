//! Fugue is a music creation tool: an [`Invention`] document describes a
//! piece as modules and the connections between them, and this library plays
//! it, changes it while it plays, and renders it offline.
//!
//! [`InventionBuilder`] builds a document into a runtime that plays through
//! an audio device; [`RenderEngine`] renders one block by block for a host
//! that owns the audio thread. [`RuntimeController`] is the control thread's
//! way into a playing piece.
//!
//! Module types come from the factories a [`ModuleRegistry`] holds: the
//! built-in ones in [`modules`], a document's own developments, those of
//! installed packages ([`pkg`]) and, with the `plugins` feature, WebAssembly
//! components. A new built-in is a [`Module`] and its [`ModuleFactory`].

pub mod agents;
#[cfg(test)]
mod alloc_counter;
pub(crate) mod audio_thread;
#[cfg(not(target_arch = "wasm32"))]
mod child_process;
pub(crate) mod control_request;
pub mod dsp;
#[cfg(test)]
mod example_catalog;
pub mod factory;
#[cfg(feature = "ffi")]
pub mod ffi;
mod flush_to_zero;
#[cfg(not(target_arch = "wasm32"))]
mod hex;
#[cfg(not(target_arch = "wasm32"))]
mod http;
#[cfg_attr(
    not(all(feature = "plugins", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
pub(crate) mod interface_naming;
pub mod invention;
mod json_size;
pub mod lookup_tables;
pub mod module_config;
#[cfg(not(target_arch = "wasm32"))]
mod module_workers;
pub mod modules;
pub mod music;
pub(crate) mod payload;
pub mod pkg;
#[cfg(all(feature = "plugins", not(target_arch = "wasm32")))]
pub mod plugins;
pub mod registry;
pub mod rpc;
pub mod scripting;
#[cfg(feature = "spectrogram")]
pub mod spectrum;
pub(crate) mod spsc;
#[cfg(not(target_arch = "wasm32"))]
mod stereo_frame_ring;
#[cfg(not(target_arch = "wasm32"))]
mod streaming;
mod sync;
#[cfg(test)]
mod test_support;
pub mod traits;
#[cfg(target_arch = "wasm32")]
pub mod wasm;
#[cfg(any(test, target_arch = "wasm32"))]
mod wasm_values;

pub use flush_to_zero::flush_to_zero_enabled;

// Re-export core traits
pub use traits::rest::{Cleared, InputBounds, Ports, Skip, Tail, Unbounded};
pub use traits::{
    tidy_key, ControlKind, ControlMeta, ControlScale, ControlSurface, ControlValue, ControlWidget,
    FeedbackCut, Module, NumberFormat, NumberHints, PortDescriptions, SinkModule, StepFields,
    StoredCells, StoredNotes, TypeLabels, DEFAULT_BLOCK_SIZE, MAX_BLOCK,
};

// Re-export factory system
pub use factory::{GraphModule, ModuleBuildResult, ModuleFactory};
pub use registry::ModuleRegistry;
pub use rpc::{
    validate_schema_version, verify_daemon_identity, BuildFingerprint, ConflictReason,
    ControlWrite, ControlWriteIntent, DaemonIdentity, DescribeModuleQuery, EventPage,
    IdentityMismatch, MetadataSource, MeterReading, ModuleDescription, ModuleTypeDetail,
    ModuleTypeIndex, ModuleTypeInfo, ModuleTypeList, ModuleTypeQuery, MutationLedger,
    MutationReceipt, MutationReply, MutationTicket, PackageInfo, PackageInstallReport,
    PackageInstallRequest, PackageList, PackageListQuery, PackageSource, RegistryScope, ReloadMode,
    ReloadOutcome, ReplayPolicy, RevisionConflict, RevisionTracker, RpcCommand, RpcError,
    RpcErrorCode, RpcEvent, RpcEventPayload, RpcEventSink, RpcRequest, RpcRequestPayload,
    RpcResponse, RpcResponsePayload, RpcSubscriptionTopic, RuntimeControlSnapshot,
    RuntimeFullSnapshot, RuntimeModuleSnapshot, RuntimePortInfo, RuntimeRevision, SaveReport,
    SeqEvent, SessionDurability, SessionSaveState, SinkStatusState, SpectrogramBinSpacing,
    SpectrogramDbReference, SpectrogramDbScale, SpectrogramEncoding, SpectrogramFrequencyAxis,
    SpectrogramLimits, SpectrogramMagnitudes, SpectrogramProvenance, SpectrogramStreamMeta,
    SpectrogramTile, SpectrogramWindow, TimelineContext, TypeDetail, RPC_SCHEMA_VERSION,
};
pub use rpc::{ListedNote, NotePage, PlayedNote};

// Re-export modules
pub use modules::{
    default_sample_rate, Adsr, AdsrFactory, AgentControls, AgentFactory, AudioBackend,
    AudioDiagnostics, AudioDiagnosticsSnapshot, AudioDriver, AudioFileSink, AudioFileSinkFactory,
    AudioFileSinkHandle, AudioFileSinkStats, Chance, ChanceFactory, Clock, ClockFactory,
    CodeControls, CodeFactory, ControlScheduler, ControlSchedulerControls, ControlSchedulerFactory,
    DacFactory, DacModule, Delay, DelayFactory, Drive, DriveFactory, Filter, FilterFactory,
    FilterType, Follower, FollowerFactory, ForcedSlow, Gain, GainCurve, GainCurveFactory,
    GainFactory, Lfo, LfoFactory, Limiter, LimiterFactory, MelodyFactory, MelodyGenerator, Memory,
    MemoryFactory, Mixer, MixerFactory, Noise, NoiseFactory, NotePlayer, NotePlayerFactory,
    NullBackend, Oscillator, OscillatorFactory, OscillatorType, SampleKit, SampleKitFactory,
    SamplePlayer, SamplePlayerFactory, SampleSlicer, SampleSlicerFactory, StreamErrorKind, Vca,
    VcaFactory, FORCED_SLOW_ENV,
};

pub use modules::sample_instrument::{zone_recordings, zone_recordings_with, ZoneRecordings};

#[cfg(not(target_arch = "wasm32"))]
pub use modules::{
    RtmpSink, RtmpSinkConfig, RtmpSinkFactory, RtmpSinkHandle, RtmpSinkStats, YoutubeSink,
    YoutubeSinkFactory, YoutubeSinkHandle, YoutubeSinkStats, OUTPUT_DEVICE_ENV,
};

// Re-export invention system
pub use invention::{
    feedback_chunks, set_feedback_chunks, validate_score, AssetSpec, AuthoredConfig, ChannelBins,
    CodeModuleRuntimeInfo, Connection, ControlAcks, ControlMove, ControlOverride, ControlRange,
    CoreVersion, DevelopmentControl, DevelopmentDefinitions, DevelopmentInput, DevelopmentOutput,
    DevelopmentSpec, Direction, DirectionChange, GraphCommandError, Invention, InventionBuilder,
    InventionHandles, InventionRuntime, LoggedBeat, LoggedConnection, LoggedEdit,
    LoggedEditOutcome, LoggedLatch, LoggedModule, LoggedRequest, LoggedSetting, LoggedValue,
    LoggedWhen, MasterLevels, ModuleSpec, NoteChange, NoteChanges, NoteHistory, NotePreview,
    NoteTime, OfflineLevels, OrchestrationRuntime, OutputBins, OutputTap, PieceChange, PlayedNotes,
    Playhead, ReloadChange, ReloadError, ReloadReport, Reloaded, RenderEditsReport, RenderEngine,
    RenderHealthWatch, RenderReport, RequestLog, RunningInvention, RuntimeConnectionInfo,
    RuntimeController, RuntimeModuleInfo, RuntimeSnapshot, RuntimeState, RuntimeStatus, Score,
    ShownControl, TimeSignature, ViewReading, FEEDBACK_CHUNKS_ENV, MAX_OUTPUT_TAPS, MAX_TAP_BINS,
    NOTES_PER_MODULE, NOTE_WORDS_LEN, PREVIEW_SAMPLE_RATE, REQUEST_LOG_CAPACITY, SCORE_SCHEMA_V1,
    TIMED_EDIT_LOG_CAPACITY,
};

// Re-export music theory
pub use music::{Note, Scale};

// Re-export package manifest types
pub use pkg::{
    parse_str as parse_pkg_str, validate as validate_pkg, Author as PkgAuthor,
    Capability as PkgCapability, DepRef as PkgDepRef, EntrySpec as PkgEntrySpec, ManifestError,
    PackageKind, PackageManifest, Requires as PkgRequires, Signing as PkgSigning,
    Target as PkgTarget, ValidationError as PkgValidationError,
};

// Re-export sample-pack entry types
pub use pkg::{
    parse_sample_pack_str, validate_sample_pack, SampleFile, SamplePackError, SamplePackManifest,
    SamplePackValidationError, SampleSlice,
};

// Re-export audio asset reference types
#[cfg(not(target_arch = "wasm32"))]
pub use pkg::{default_packages_dir, resolve_package_asset, ResolvedPackageAsset};
pub use pkg::{AudioAssetRef, PackageAudioRef};

// Re-export lockfile types
#[cfg(not(target_arch = "wasm32"))]
pub use pkg::{compute_file_hashes, compute_integrity};
pub use pkg::{LockError, LockSource, LockedPackage, Lockfile, LOCKFILE_NAME, LOCKFILE_VERSION};

#[cfg(all(feature = "plugins", not(target_arch = "wasm32")))]
pub use plugins::wasm::{
    load_component_module, load_manifest_module, WasmModule, WasmModuleFactory, WasmModuleHandle,
    CACHE_DIR_ENV as WASM_CACHE_DIR_ENV,
};
