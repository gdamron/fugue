//! Core module traits and signal routing primitives.
//!
//! This module provides the fundamental abstraction for building synthesis graphs:
//! - [`Module`] - The unified trait for all audio processing components with named ports
//! - [`SinkModule`] - Trait for modules that output to external destinations (audio, file, network)
//! - [`ControlMeta`] - Metadata describing a module control for UI/REPL discovery
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::control_request::{
    Automation, BeatTable, ControlCells, ControlIndex, ControlTable, Refusal, RtValue, Timeline,
};
use crate::invention::declared::{Declaration, Queued, Route, WriteOptions};
use crate::invention::timelines::Enclosure;
use crate::payload::{Payload, Retired};

mod control_hints;
mod control_meta;
mod control_validation;
pub(crate) mod exact_number;
mod feedback_cut;
pub(crate) mod labels;
mod port_descriptions;
pub mod rest;
mod stored_notes;

pub use control_hints::{ControlScale, ControlWidget, NumberFormat, NumberHints};
pub use control_validation::ControlSurfaceMap;
pub(crate) use control_validation::{check_finite, check_listed_control, read_only};
pub use feedback_cut::FeedbackCut;
pub use labels::{tidy_key, TypeLabels};
pub use port_descriptions::PortDescriptions;
pub use stored_notes::{StepFields, StoredCells, StoredNotes};

/// Maximum number of frames the engine processes in a single block.
///
/// Modules size their per-port buffers to this length; the signal graph never
/// requests a `frames` count larger than `MAX_BLOCK` in a single
/// [`Module::process`] call. The actual block size used at runtime is
/// configurable (see [`crate::RenderEngine`]) and defaults to
/// [`DEFAULT_BLOCK_SIZE`], but it is always `<= MAX_BLOCK`.
pub const MAX_BLOCK: usize = 1024;

/// Default audio processing block size in frames.
///
/// Chosen as a DAW-typical balance between per-call amortization and
/// feedback/control latency. Configurable per engine instance.
pub const DEFAULT_BLOCK_SIZE: usize = 64;

/// Runtime value for a module control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ControlValue {
    Number(f32),
    Bool(bool),
    String(String),
}

impl ControlValue {
    pub fn as_number(&self) -> Result<f32, String> {
        match self {
            Self::Number(value) => Ok(*value),
            _ => Err("Expected numeric control value".to_string()),
        }
    }

    pub fn as_bool(&self) -> Result<bool, String> {
        match self {
            Self::Bool(value) => Ok(*value),
            _ => Err("Expected boolean control value".to_string()),
        }
    }

    pub fn as_string(&self) -> Result<&str, String> {
        match self {
            Self::String(value) => Ok(value),
            _ => Err("Expected string control value".to_string()),
        }
    }

    /// Best-effort coercion of this value to the shape declared by `kind`.
    ///
    /// MCP clients (and other JSON front-ends) sometimes deliver every control
    /// value as a string — a numeric control receives `"0.74"` rather than
    /// `0.74` — or hand a bare number to a string control. Coercing against the
    /// control's own declared kind lets those writes land without guessing:
    /// the kind states exactly what the control expects. Values that already
    /// match the kind, or that cannot represent it (e.g. a non-numeric string
    /// for a number control), pass through unchanged so the module setter stays
    /// the single source of validation errors.
    pub fn coerced_to(self, kind: &ControlKind) -> ControlValue {
        match kind {
            ControlKind::Number { .. } => match self {
                Self::String(value) => match value.trim().parse::<f32>() {
                    Ok(number) => Self::Number(number),
                    Err(_) => Self::String(value),
                },
                other => other,
            },
            ControlKind::Bool => match self {
                Self::String(value) => match value.trim() {
                    "true" => Self::Bool(true),
                    "false" => Self::Bool(false),
                    _ => Self::String(value),
                },
                other => other,
            },
            ControlKind::String { .. } => match self {
                Self::Number(value) => Self::String(value.to_string()),
                Self::Bool(value) => Self::String(value.to_string()),
                other => other,
            },
        }
    }
}

impl From<f32> for ControlValue {
    fn from(value: f32) -> Self {
        Self::Number(value)
    }
}

impl From<bool> for ControlValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<String> for ControlValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for ControlValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}

/// Type-specific metadata describing a control value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub enum ControlKind {
    /// A number an editor offers from `min` to `max`, with optional
    /// [`NumberHints`] on how to show it (left out of the wire form when
    /// none is set).
    Number {
        min: f32,
        max: f32,
        #[serde(default, skip_serializing_if = "NumberHints::is_empty")]
        hints: NumberHints,
    },
    Bool,
    String {
        options: Option<Vec<String>>,
    },
}

/// Metadata about a single control exposed by a module.
///
/// Controls are parameters that can be adjusted at runtime via user interaction
/// (knobs, sliders, buttons). This metadata enables UIs to display appropriate
/// widgets with correct ranges and labels.
///
/// # Example
///
/// ```rust,ignore
/// ControlMeta {
///     key: "attack".to_string(),
///     description: "Attack time in seconds".to_string(),
///     default: ControlValue::Number(0.01),
///     declared_default: None,
///     kind: ControlKind::Number { min: 0.0, max: 10.0, hints: NumberHints::default() },
///     read_only: false,
///     event: false,
///     label: None,
///     option_labels: Default::default(),
///     widget: None,
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ControlMeta {
    /// The control key (e.g., "attack", "level.0", "type")
    pub key: String,
    /// Human-readable description
    pub description: String,
    /// Default value: for a running control (one a module holds, listed or
    /// described), the value it holds (a development's exposed control, other
    /// than a payload, the value it was built at); for a control described
    /// from its type alone, the value it starts at. A module description or
    /// control listing leaves it out where the value is too large to carry
    /// and names the control in `values_omitted`; read without it, it is an
    /// empty text. The declared default is `declared_default` where given,
    /// else this; [`ControlMeta::declared`] reads it so.
    #[serde(default = "left_out_default")]
    pub default: ControlValue,
    /// The declared default: the value the control's type starts it at
    /// when a piece leaves it out (for a development, the value its
    /// definition starts it at), given only where it differs from
    /// `default`, so a control holding it serializes as before. The
    /// declared default is this where given, else `default`;
    /// [`ControlMeta::declared`] reads it so.
    ///
    /// Some controls declare none, and give none here: a payload (which no
    /// single value holds), text a reader or its host holds (a prompt, a
    /// status), and a read-only control (only its module writes it). For
    /// those, the rule above reads the value held: a client offering a
    /// reset needs its own rule for them, and a read-only control has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_default: Option<ControlValue>,
    /// Value constraints and editor hints
    pub kind: ControlKind,
    /// Whether only the module writes it, as it plays (a clock's position):
    /// editors show its value rather than offer to change it, and every
    /// write is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// Whether it is a one-shot (a reset, a trigger): a write fires it
    /// rather than setting a state, so editors never show it as a switch
    /// that holds a value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub event: bool,
    /// What a person reads for it ("Pulse width"), when its type declares
    /// a label that says more than [`tidy_key`] of its key, or the piece
    /// lists it to show with a label of its own (see
    /// [`crate::invention::shown_controls`]), which wins; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// For a choice, labels of its options by option ("lowpass": "Low-pass"),
    /// each only where it says more than the tidied option; a write still
    /// names the option.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub option_labels: BTreeMap<String, String>,
    /// The editor its type prefers for it; absent when it declares none,
    /// and editors choose by its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget: Option<ControlWidget>,
}

/// A listed default left out for its size, as read back.
fn left_out_default() -> ControlValue {
    ControlValue::String(String::new())
}

/// Shared runtime control surface for a module.
pub trait ControlSurface: Send + Sync {
    fn controls(&self) -> Vec<ControlMeta>;
    fn get_control(&self, key: &str) -> Result<ControlValue, String>;
    fn set_control(&self, key: &str, value: ControlValue) -> Result<(), String>;

    /// Ids of modules whose controls this module writes while processing,
    /// mirroring [`Module::control_targets`] for the module behind this
    /// surface. A live graph compiles its process order on the control
    /// thread, where only the surface is reachable, so a module that declares
    /// control targets must report the same targets here.
    ///
    /// Control-thread only; implementations may lock and allocate.
    fn control_targets(&self) -> Vec<String> {
        Vec::new()
    }

    /// Checks, changing nothing, that [`Self::set_control`] would accept
    /// `value` (already coerced, see [`Self::coerce_value`]) for `key`, so a
    /// batch of writes can be refused before any of them lands. `surfaces`
    /// is the directory as it will be when the write lands, for values that
    /// name other modules.
    ///
    /// Refuses what the setter refuses before it changes anything: unknown
    /// and read-only keys, values of the wrong kind, numbers that are not
    /// finite, and strings the setter cannot parse (unknown options,
    /// malformed JSON). Only what a write alone can discover, such as a
    /// sample failing to load, may still fail when set. The default checks
    /// the kind `key` declares in [`Self::controls`]; surfaces with
    /// read-only or parsed controls override it.
    fn validate_control(
        &self,
        key: &str,
        value: &ControlValue,
        surfaces: &ControlSurfaceMap,
    ) -> Result<(), String> {
        let _ = surfaces;
        check_listed_control(&self.controls(), key, value)
    }

    /// The write that a write of `value` to `key` is, when `key` is a part
    /// of another control (a cell sequencer's `cells.3`, cell 3 of its
    /// `cells`): that control's key and its whole new value, built from
    /// its value now, or why the part refuses `value`. `None` for a key
    /// that is no part. A caller recording a write records the whole.
    /// Control thread.
    #[doc(hidden)]
    fn whole_write(
        &self,
        key: &str,
        value: &ControlValue,
    ) -> Option<Result<(String, ControlValue), String>> {
        let _ = (key, value);
        None
    }

    /// The turn a writer of a part of another control takes from reading
    /// the whole to writing it (see [`Self::whole_write`]), so two part
    /// writes never build on the same whole. `None` for a surface with no
    /// parts. Taken before the surface's other locks. Control thread.
    #[doc(hidden)]
    fn part_turn(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        None
    }

    /// Binds a declared module's surface to the `route` its writes take
    /// from now on, applying to `module` (the instance behind this surface,
    /// not yet running) the controls written while it was building.
    /// Called once by whatever is about to run the module; a surface
    /// declaring nothing ignores it.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn bind(&self, route: Route, module: &mut dyn Module) {
        let _ = (route, module);
    }

    /// [`Self::set_control`] from a front door, as `options` say (who wrote
    /// it, its rank, its ttl, whether it is authored), saying what the
    /// write saw as it was queued and the request it became, if any. A
    /// surface declaring nothing takes the write in its setter, on the
    /// control thread: the default ignores `options`. Every surface over declared
    /// controls, and a development or wrapper forwarding to one, overrides
    /// it. Control thread.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn submit(
        &self,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
    ) -> Result<Queued, String> {
        let _ = options;
        self.set_control(key, value).map(|()| Queued::default())
    }

    /// Writes `key` where it is undeclared: the whole of an undeclared
    /// control (host state a control thread keeps, such as an agent's
    /// prompt), nothing of a declared one, and a development's undeclared
    /// aliases. Control thread.
    #[doc(hidden)]
    fn set_undeclared(&self, key: &str, value: ControlValue) -> Result<(), String> {
        self.set_control(key, value)
    }

    /// Whether a write to `key` reaches an undeclared control, which takes
    /// it without a request, so a request log cannot replay it: the whole
    /// of an undeclared control, and a development's undeclared aliases.
    #[doc(hidden)]
    fn writes_undeclared(&self, key: &str) -> bool {
        !self.declares(key)
    }

    /// Writes `key`'s undeclared aliases to `value`, just applied to its
    /// declared part without a front door (a request log's replay), as a
    /// front door's write to `key` writes them. Nothing for a surface with
    /// no such alias. Control thread.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn follow_declared(&self, key: &str, value: RtValue) -> Result<(), String> {
        let _ = (key, value);
        Ok(())
    }

    /// Builds payload control `key`'s write of `value`: the payload and
    /// what the control reads back as. `None` for a key this surface does
    /// not build payloads for (a codec builds them, or it is no payload).
    /// A development aliasing `key` hands the result on, since only the
    /// module's own surface can build it. Control thread.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn prepare_payload(
        &self,
        key: &str,
        value: &ControlValue,
    ) -> Option<Result<(Payload, ControlValue), String>> {
        let _ = (key, value);
        None
    }

    /// Opens a surface [`bound`](Self::bind) to a change still being
    /// prepared to `route`, once that change has committed. A surface
    /// declaring nothing ignores it.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn activate(&self, route: Route) {
        let _ = route;
    }

    /// Refuses every later write: the module behind this surface was
    /// removed or replaced. A surface declaring nothing ignores it.
    #[doc(hidden)]
    fn retire(&self) {}

    /// The number control `key` holds, as [`Self::get_control`] reads it, or
    /// `None` when it holds no number (a choice, a flag, a payload) or the
    /// surface has no such control. A declared surface answers without
    /// allocating, whether the control exists or not, and reads a part as
    /// `None`; the default reads [`Self::get_control`], whose refusal is a
    /// message.
    #[doc(hidden)]
    fn read_number(&self, key: &str) -> Option<f32> {
        match self.get_control(key) {
            Ok(ControlValue::Number(value)) => Some(value),
            _ => None,
        }
    }

    /// Whether `key` is one of this surface's declared controls. Such a
    /// control is never written through [`Self::set_control`] from the
    /// audio thread: automation writes it, or it cannot be scheduled.
    #[doc(hidden)]
    fn declares(&self, key: &str) -> bool {
        let _ = key;
        false
    }

    /// Whether `key` is an undeclared control that refuses every write (an
    /// agent's telemetry, or what its build fixed): a reload never writes
    /// it to follow a config change, but rebuilds the module. False by
    /// default. Control thread.
    #[doc(hidden)]
    fn refuses_writes(&self, key: &str) -> bool {
        let _ = key;
        false
    }

    /// The declared control `key`, for a development aliasing it, or `None`
    /// for an undeclared one. Control thread.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn declaration(&self, key: &str) -> Option<Declaration> {
        let _ = key;
        None
    }

    /// The range a number written to `key` is held within, as its module
    /// clamps it when the write applies, or `None` for a control that
    /// holds whatever finite number it is given (a clock's tempo, say).
    /// It can be wider than the range [`Self::controls`] lists for editors:
    /// an oscillator lists 20 to 20000 Hz but plays a 5 Hz write. Control
    /// thread.
    #[doc(hidden)]
    fn held_range(&self, key: &str) -> Option<(f32, f32)> {
        self.declaration(key)?.decl.clamp
    }

    /// Whether every check a batch makes of a write here reads the same on
    /// any instance built alike, whatever values it holds: the controls it
    /// lists (keys and kinds), what each write takes, the range it holds a
    /// number in, and which keys are events, whole numbers or parts are
    /// all fixed when it is built, and no write changes what another may
    /// take. Then a batch checks a surviving module's writes on the module
    /// as it runs, rather than on a copy built as authored, which would
    /// answer every check alike (see `edits::apply::facts`); and a
    /// development whose rules are fixed checks a write reaching several
    /// inner modules built alike (a voices instance's voices) on the first
    /// of them alone, in `validate_control` and `held_range`, which live
    /// and direct writes use too. False by
    /// default: a surface whose controls a value reshapes (a count that
    /// sizes others, a part of a whole, a payload, a schedule naming
    /// modules) is checked on its copy. Control thread.
    #[doc(hidden)]
    fn rules_fixed_at_build(&self) -> bool {
        false
    }

    /// The declared control `key`, as automation on the audio thread writes
    /// it (see [`crate::control_request::Automation`]), or `None` for an
    /// undeclared control, or one automation cannot write. Control
    /// thread: resolved once, when a schedule is.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn automation(&self, key: &str) -> Option<Automation> {
        let _ = key;
        None
    }

    /// This surface as `Any`, for a runtime host that owns the module behind
    /// it (the agent worker writes the agent's read-only telemetry through
    /// its concrete controls). `None` by default. Control thread.
    #[doc(hidden)]
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }

    /// [`ControlSurface::as_any`], mutably, for a surface no one else holds
    /// yet (one just built, before the edit that built it publishes).
    /// `None` by default. Control thread.
    #[doc(hidden)]
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }

    /// Coerces `value` to `key`'s declared [`ControlKind`] via
    /// [`ControlValue::coerced_to`]. Unknown keys pass through untouched so
    /// [`ControlSurface::set_control`] still owns the "unknown control" error.
    /// Control-plane callers use this so a write survives a client that
    /// stringifies values; it is not for the audio thread (it allocates via
    /// [`ControlSurface::controls`]). A whole-number control keeps number
    /// text an f32 would misread, for its declaration to read exactly (see
    /// `exact_number`).
    fn coerce_value(&self, key: &str, value: ControlValue) -> ControlValue {
        if exact_number::keeps_text(&value) && self.is_whole(key) {
            return value;
        }
        match self.controls().into_iter().find(|meta| meta.key == key) {
            Some(meta) => value.coerced_to(&meta.kind),
            None => value,
        }
    }

    /// Whether `key` is declared a whole-number control. Control thread.
    #[doc(hidden)]
    fn is_whole(&self, key: &str) -> bool {
        self.declaration(key).is_some_and(|found| {
            matches!(
                found.decl.kind,
                crate::control_request::DeclKind::Integer { .. }
            )
        })
    }
}

/// The core abstraction for all synthesis components.
///
/// Every module in the synthesis graph implements this trait.
/// Modules process a **block** of audio frames at a time. Each module owns one
/// pre-allocated buffer per input and output port (sized to [`MAX_BLOCK`]). The
/// signal graph copies upstream output blocks into a module's input buffers,
/// calls [`Module::process`] for the block, then reads the module's output
/// buffers to feed downstream modules.
///
/// All signals are `f32` values. The meaning of a signal is determined by which port
/// it connects to, not by its type. This design mirrors real modular synthesizers where
/// everything is voltage.
///
/// # Example
///
/// ```rust,ignore
/// use fugue::{Module, MAX_BLOCK};
///
/// struct Vca {
///     audio_in: [f32; MAX_BLOCK],
///     cv_in: [f32; MAX_BLOCK],
///     audio_out: [f32; MAX_BLOCK],
/// }
///
/// impl Module for Vca {
///     fn name(&self) -> &str { "Vca" }
///
///     fn inputs(&self) -> &[&str] { &["audio", "cv"] }
///     fn outputs(&self) -> &[&str] { &["audio"] }
///
///     fn process(&mut self, frames: usize) -> bool {
///         for i in 0..frames {
///             self.audio_out[i] = self.audio_in[i] * self.cv_in[i];
///         }
///         true
///     }
///
///     fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
///         match index {
///             0 => &mut self.audio_in,
///             _ => &mut self.cv_in,
///         }
///     }
///
///     fn output_block(&self, _index: usize) -> &[f32] { &self.audio_out }
///
///     fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
///         let buf = match port {
///             "audio" => &mut self.audio_in,
///             "cv" => &mut self.cv_in,
///             _ => return Err(format!("Unknown input port: {}", port)),
///         };
///         buf.fill(value);
///         Ok(())
///     }
///
///     fn get_output(&self, port: &str) -> Result<f32, String> {
///         match port {
///             "audio" => Ok(self.audio_out[0]),
///             _ => Err(format!("Unknown output port: {}", port)),
///         }
///     }
/// }
/// ```
pub trait Module: Send {
    /// Returns the module's name for debugging purposes.
    fn name(&self) -> &str;

    /// Processes a block of `frames` audio frames (always `<= MAX_BLOCK`).
    ///
    /// On entry, each connected input port's buffer holds `frames` samples of
    /// upstream signal (see [`Module::input_block_mut`]); an unconnected
    /// input buffer holds silence (zeros), or the value last written to it
    /// with [`Module::set_input`], which graph edits leave in place while the
    /// port stays unconnected. Modules may arbitrate via
    /// [`Module::set_input_connected`]. The module must write `frames` samples
    /// to each of its output port buffers.
    ///
    /// Returns `true` if the module is still active, `false` if it should be removed.
    fn process(&mut self, frames: usize) -> bool;

    /// The minimum delay this module guarantees, which lets a feedback loop
    /// through it run in chunks (see [`FeedbackCut`]). `None`, the default,
    /// guarantees none. Read when a topology compiles, never per block.
    fn feedback_cut(&self) -> Option<FeedbackCut> {
        None
    }

    /// Writes the next `frames` output frames (at most the cut's frames)
    /// from the module's history and its inputs other than the cut's
    /// absorbed ones. Called only on a module declaring a cut, in place of
    /// [`Module::process`], and always followed by [`Module::absorb`] over
    /// the same frames.
    fn emit(&mut self, frames: usize) {
        let _ = frames;
    }

    /// Takes in the cut's absorbed inputs for the `frames` frames the last
    /// [`Module::emit`] wrote.
    fn absorb(&mut self, frames: usize) {
        let _ = frames;
    }

    /// Returns the names of all input ports this module accepts.
    ///
    /// Port names should be stable and descriptive (e.g., "frequency", "gate", "frequency_mod", "level").
    fn inputs(&self) -> &[&str];

    /// Returns the names of all output ports this module provides.
    ///
    /// Port names should be stable and descriptive (e.g., "audio", "trigger", "envelope").
    fn outputs(&self) -> &[&str];

    /// Mutable access to an input port's block buffer.
    ///
    /// The signal graph copies the upstream output block into `[..frames]`
    /// before calling [`Module::process`]. The returned slice must be at least
    /// `MAX_BLOCK` long. Called on the audio hot path; must not allocate.
    fn input_block_mut(&mut self, index: usize) -> &mut [f32];

    /// Read-only access to an output port's block buffer.
    ///
    /// Valid for `[..frames]` after [`Module::process`] has run. The returned
    /// slice must be at least `MAX_BLOCK` long. Called on the audio hot path;
    /// must not allocate.
    fn output_block(&self, index: usize) -> &[f32];

    /// Sets a named input port to a constant value across its whole buffer.
    ///
    /// Convenience for queued input writes (applied at the start of a block)
    /// and tests — not the per-block routing path. Modules that arbitrate between a
    /// connected signal and a control default should also mark the port
    /// connected here. Returns an error if the port name is not recognized.
    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String>;

    /// Gets the most recent value from a named output port (frame 0 of the
    /// output block). Convenience for tests/inspection, not the hot path.
    ///
    /// Returns an error if the port name is not recognized.
    fn get_output(&self, port: &str) -> Result<f32, String>;

    /// Resolves an input port name to a stable index. Topology-change path,
    /// not the audio hot path.
    fn input_port_index(&self, name: &str) -> Option<usize> {
        self.inputs().iter().position(|n| *n == name)
    }

    /// Resolves an output port name to a stable index. Topology-change path.
    fn output_port_index(&self, name: &str) -> Option<usize> {
        self.outputs().iter().position(|n| *n == name)
    }

    /// Declares whether an input port is fed by an upstream connection.
    ///
    /// Called by the signal graph on topology change (never on the hot path):
    /// with `true` for every connected port, and with `false` for a port it
    /// disconnects or, on a module starting fresh, finds unconnected. A port
    /// that stays unconnected is not declared again, so whatever
    /// [`Module::set_input`] recorded for it stands. Modules that arbitrate
    /// between an incoming signal and a control default (e.g. an
    /// oscillator's `frequency` port) override this to record connectivity.
    /// The default ignores it — most modules simply read their input buffers
    /// (silence when unconnected, unless written).
    fn set_input_connected(&mut self, _index: usize, _connected: bool) {}

    /// Where input port `index` comes to rest once an edit unpatches it:
    /// what the module reads from it unconnected, in the input's own units.
    ///
    /// Unpatching an input would step what the module hears from the value
    /// the connection last carried to this one, a click on audio and a jump
    /// on a modulated parameter. Instead the signal graph holds the input
    /// there and glides it here over a few milliseconds, the port still
    /// declared connected, and only then lets it go (see
    /// [`Module::set_input_connected`]). Called on the audio thread as an
    /// edit installs: it must not allocate, lock or free.
    ///
    /// The default, 0, is what an unconnected input holds. A port that
    /// yields to a control when unconnected (an oscillator's `frequency`)
    /// rests at that control's value. `None` lets the port go at once, as
    /// before: for one whose value selects rather than sets (a key, a cell,
    /// a tempo), or whose unconnected meaning no value reaches (a right
    /// input that falls back to the left).
    ///
    /// Only a port losing its last connection rests. One that loses some of
    /// several stays connected, and the graph glides it from the old sum to
    /// the new whatever this returns.
    fn input_rest(&self, _index: usize) -> Option<f32> {
        Some(0.0)
    }

    /// Whether a cable an edit patches into input port `index` fades in
    /// rather than stepping in: true for an audio input, false for a gate,
    /// a clock, a pitch or any other input whose value means something the
    /// instant it arrives.
    ///
    /// Patching a sounding source into an audio input would step what the
    /// module hears, a click. Instead the graph ramps the new cable in from
    /// silence over a few milliseconds (and, when the same edit unpatches
    /// another cable from the port, glides that one out meanwhile: a
    /// crossfade). Called on the audio thread as an edit installs: it must
    /// not allocate, lock or free.
    ///
    /// The default goes by the port's name: `audio` and its variants
    /// (`audio_left`, `audio.0`) and `sidechain` fade in. A module whose
    /// audio inputs are named otherwise, or whose `audio`-named input is not
    /// audio, overrides it. A catalog test lists every module's decision.
    fn input_fades_in(&self, index: usize) -> bool {
        self.inputs()
            .get(index)
            .is_some_and(|name| name.starts_with("audio") || *name == "sidechain")
    }

    /// For resting (see [`rest`]): `Some(inputs)` when output port `output`
    /// is exactly zero now and stays exactly zero, however long the module
    /// is not processed, for as long as each input in `inputs` carries only
    /// zeros. An envelope at rest with its gate low (`Some(gate)`); a vca
    /// whose level is patched (`Some(level)`). `None`, the default, when it
    /// may sound. Asked on the audio thread after a block the module
    /// processed: it must not allocate, lock or free.
    fn silent_while(&self, _output: usize) -> Option<rest::Ports> {
        None
    }

    /// For resting (see [`rest`]): whether the module can be skipped while
    /// its holder rests without changing what is heard later, and how.
    /// The default, [`rest::Skip::Never`], keeps the holder awake. Asked
    /// on the audio thread after a block the module processed.
    fn skip(&self, _inputs: &dyn rest::InputBounds) -> rest::Skip {
        rest::Skip::Never
    }

    /// For resting: the lowest and highest values output port `output` can
    /// carry from now on, whatever the module's inputs carry, when they are
    /// known (an LFO's unipolar output stays within 0 and 1). `None`, the
    /// default, when they are not. Lets a module downstream bound how long
    /// it takes to settle (see [`rest::InputBounds`]).
    fn output_bounds(&self, _output: usize) -> Option<(f32, f32)> {
        None
    }

    /// Moves the module on by `frames` frames it was not processed for,
    /// exactly as processing them would have, for one whose
    /// [`Module::skip`] said [`rest::Skip::Exact`]: in constant time,
    /// however many frames. Called on the audio thread as its holder wakes,
    /// with the inputs `skip` named holding the values they had.
    fn advance(&mut self, _frames: u64) {}

    /// For resting (see [`rest`]): whether this module rings down, a body
    /// or an echo that never reaches silence by itself, or only long after
    /// anyone can hear it, so that the instance holding it may retire its
    /// tail (see [`rest::Tail`]). Asked once, as its holder is built.
    fn rings_down(&self) -> bool {
        false
    }

    /// For a module that [`rings down`](Module::rings_down): the tail it
    /// holds now, or `None` when it holds none (it is at rest, or was
    /// never struck). Asked on the audio thread after a block the module
    /// processed: it must not allocate, lock or free.
    fn tail(&self) -> Option<rest::Tail> {
        None
    }

    /// Retires the tail [`Module::tail`] said could be cleared: puts the
    /// module where it would be had the tail rung out, so that it answers
    /// as [`rest::Tail::cleared`] said. Called on the audio thread, in
    /// bounded time, with nothing allocated, locked or freed.
    fn retire(&mut self) {}

    /// How many times the development instances in this module, itself
    /// included and at any depth, retired a tail since it was built. For
    /// tests and benches.
    fn tails_retired(&self) -> u64 {
        0
    }

    /// How many development instances in this module, itself included and
    /// at any depth, rested through the last block (see [`rest`]). For
    /// tests and benches.
    fn resting_instances(&self) -> usize {
        0
    }

    /// How many development instances this module is, itself included and
    /// at any depth (each voice of a voiced instance counts): the voices a
    /// render reports as resting or awake. Asked on the audio thread, where
    /// it must not allocate, lock or free.
    fn development_instances(&self) -> usize {
        0
    }

    /// The warm-up, in module-frames, the development instances resting
    /// in this module (itself included) owe, at any depth. Asked on the
    /// audio thread as the instance holding it goes to rest.
    fn warm_owed(&self) -> u64 {
        0
    }

    /// Whether an automation write is waiting for this module or, in a
    /// development, for any module inside it: a resting instance wakes for
    /// one. One `Relaxed` load per declared module.
    fn automation_waiting(&self) -> bool {
        self.declared()
            .is_some_and(|(_, cells)| cells.automation_waiting())
    }

    /// Ids of modules whose controls this module writes during
    /// [`Module::process`] (e.g. the control scheduler's targets).
    ///
    /// The signal graph treats these as ordering dependencies when compiling
    /// the process order, so a scheduled control write lands before its
    /// target processes the same block. A dependency that forms a cycle
    /// (e.g. scheduling the clock that drives the scheduler) folds both
    /// modules into a feedback group, processed sample-by-sample.
    ///
    /// Called on topology change, never on the audio hot path;
    /// implementations may briefly lock and allocate.
    fn control_targets(&self) -> Vec<String> {
        Vec::new()
    }

    /// Called once on the control thread after a newly built instance is
    /// attached and before it is published to the audio thread. Do here any
    /// one-time work the first [`Module::process`] would otherwise do on the
    /// audio thread, such as adopting shared state that needs a lock or an
    /// allocation. May lock and allocate. The default does nothing.
    fn prepare_for_publication(&mut self) {}

    /// This instance as [`std::any::Any`], so the instance built to replace
    /// it can recognize it (see [`Module::inherit`]). The default, `None`,
    /// hands nothing on.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }

    /// Takes over what is being heard from `previous`, the running instance
    /// this newly built one replaces when an edit rebuilds the module in
    /// place (a reload that changes its config, say), so the rebuild does
    /// not step the output. A module typically recognizes a predecessor of
    /// its own type through [`Module::as_any`] and ignores any other.
    /// Returns whether it took over; the graph then also gives it
    /// `previous`'s last outputs as its feedback carry (what a delayed edge
    /// out of it reads), so a loop through it does not drop out either.
    /// So a module may return true only when its outputs match
    /// `previous`'s port for port, in the same order.
    ///
    /// Runs on the audio thread as the edit installs, after `previous` has
    /// processed its last block and before this instance processes its
    /// first. It must not allocate, free, lock or block. Several edits can
    /// install in one block, so `previous` may itself be a replacement that
    /// has only inherited and not yet played: a module that inherits must
    /// leave itself able to hand the same state on. The default takes
    /// nothing over and returns false: the replacement starts fresh.
    fn inherit(&mut self, previous: &dyn Module) -> bool {
        let _ = previous;
        false
    }

    /// [`Module::as_any`], mutably, so the instance built to replace this
    /// one can take parts of it over (see [`Module::take_over`]). The
    /// default, `None`, hands nothing over.
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }

    /// Takes over from `previous` as [`Module::inherit`] does, but may also
    /// move parts out of it, leaving parts of its own in their place to be
    /// freed with `previous` on a control thread: a development instance
    /// playing voices whose count an edit changes moves the voices still
    /// sounding into itself. The same rules as `inherit` hold: audio
    /// thread, nothing allocated, freed, locked or blocked, and true only
    /// when its outputs match `previous`'s port for port. The graph calls
    /// this rather than `inherit`; the default inherits.
    fn take_over(&mut self, previous: &mut dyn Module) -> bool {
        self.inherit(previous)
    }

    /// This module's declared controls and the cells it publishes their
    /// values to, once it takes control requests. A module that
    /// returns `None` declares none: its surface, if it has one, takes
    /// every write in its setter, on the control thread.
    ///
    /// Crate-internal for now: first-party modules only, until the plugin
    /// interface can declare controls.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        None
    }

    /// Applies `value` to declared control `control` and returns the value
    /// the control now holds (after any clamping), or refuses it.
    ///
    /// Runs on the audio thread, between [`Module::process`] calls, at the
    /// sample the request is due, so the module needs no synchronization of
    /// its own and no sample offset: it sets its state as a plain setter. It
    /// must not allocate, free, lock or block. `value` is of the kind the
    /// table declares (a control thread coerced it), though a module still
    /// refuses one it cannot hold. Applying the value a control holds
    /// changes nothing, except for an event.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        let _ = (control, value);
        Err(Refusal::Unsupported)
    }

    /// Calls `f` with each other declared control a write to `control`
    /// reaches, so the write is weighed against their holds and its hold
    /// covers them (see `control_request::take_hold`): a development's
    /// aliases, and theirs in a nested one; or the module's own controls
    /// the write rewrites, as a whole-scale replacement rewrites each
    /// position. Name only what the write overwrites, never a control it
    /// merely brings into play. Allocation-, free- and lock-free, and
    /// bounded: called on the audio thread for every write.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn for_each_alias(
        &self,
        control: ControlIndex,
        f: &mut dyn FnMut(&ControlTable, &ControlCells, ControlIndex),
    ) {
        let _ = (control, f);
    }

    /// Where a development's `control` stands, as a ramp starting on it
    /// reads it: its first alias's value, through nested developments to
    /// the leaf, automation written and not yet taken included. `None` for
    /// a module that aliases nothing. Allocation-, free- and lock-free.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn alias_value(&self, control: ControlIndex) -> Option<RtValue> {
        let _ = control;
        None
    }

    /// This module's beat timeline, when it keeps one (a clock), for the
    /// audio thread to place requests timed in beats on. Read between
    /// [`Module::process`] calls only.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn timeline(&self) -> Option<&dyn Timeline> {
        None
    }

    /// For a module keeping a [`Module::timeline`]: a token telling this
    /// instance from every other built (never reused), and how many beats
    /// apart the gates of output `port` rise (a clock's `beat_x4`: a
    /// quarter). A table gated from it steps that far on the clock's beat
    /// grid, whatever the gates' length. `None` for any other output.
    #[doc(hidden)]
    fn gate_beats(&self, port: &str) -> Option<(u64, f64)> {
        let _ = port;
        None
    }

    /// For a module that times its gates by measuring the gap between its
    /// clock input's edges (a sequencer): that input, so the graph can tell
    /// it how far apart the edges will be before it has measured two.
    /// `None` for any other module.
    #[doc(hidden)]
    fn measured_clock_input(&self) -> Option<&'static str> {
        None
    }

    /// For a module with a [`Module::measured_clock_input`] fed by a
    /// clock's gate output: how many samples apart that output's gates rise
    /// at the clock's tempo, handed over when the modules, their routes or
    /// the clock's tempo change. The module times the step its next edge
    /// starts by it rather than by the gap that edge closes, then measures
    /// again; the step under way keeps its length. Called on the audio
    /// thread between [`Module::process`] calls; allocation- and lock-free.
    #[doc(hidden)]
    fn expect_clock_step(&mut self, samples: u32) {
        let _ = samples;
    }

    /// The table this module plays automation from (a scheduler's), for
    /// the graph's request drain to play in place, at the sample each
    /// step's beat falls on (see `crate::control_request::BeatTable`).
    /// Read between [`Module::process`] calls only.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn beat_table(&self) -> Option<&dyn BeatTable> {
        None
    }

    /// [`Module::timeline`], to latch (see `Timeline::latch`).
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn timeline_mut(&mut self) -> Option<&mut dyn Timeline> {
        None
    }

    /// A development's signal flow seen from outside, for working out the
    /// clock that drives a module (see `crate::invention::timelines`). Read
    /// on a control thread, while a topology is compiled.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn enclosure(&self) -> Option<&std::sync::Arc<Enclosure>> {
        None
    }

    /// Keeps `payload` as declared payload control `control`'s value and
    /// returns the value it replaces, or refuses it and hands it back.
    ///
    /// As [`Module::apply`]: on the audio thread, between `process` calls,
    /// allocation-, free- and lock-free. The module never drops either
    /// value: its caller retires them off the audio thread (see
    /// `crate::payload`).
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn apply_payload(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        let _ = control;
        Err((Refusal::Unsupported, payload))
    }

    /// Finishes the events applied since the last [`Module::process`] as
    /// they would finish rendering, once late requests' events have
    /// applied, so a write due later never reaches back to an event due
    /// before it. A module whose event reads a value as it
    /// sounds (a note off reading the release) reads it here. On the audio
    /// thread, as [`Module::apply`].
    #[doc(hidden)]
    fn finish_events(&mut self) {}

    /// Module-local control metadata, for using a module outside a graph.
    fn controls(&self) -> Vec<ControlMeta> {
        vec![]
    }

    /// Module-local numeric control getter.
    fn get_control(&self, _key: &str) -> Result<f32, String> {
        Err("Module has no controls".to_string())
    }

    /// Module-local numeric control setter.
    fn set_control(&mut self, _key: &str, _value: f32) -> Result<(), String> {
        Err("Module has no controls".to_string())
    }
}

/// Output from a sink module.
///
/// Supports stereo output. Mono sources should use [`SinkOutput::mono`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SinkOutput {
    pub left: f32,
    pub right: f32,
}

impl SinkOutput {
    /// Creates a mono sink output.
    pub fn mono(sample: f32) -> Self {
        Self {
            left: sample,
            right: sample,
        }
    }

    /// Creates a stereo sink output.
    pub fn stereo(left: f32, right: f32) -> Self {
        Self { left, right }
    }
}

/// A module that collects output for external destinations.
///
/// Sink modules are the final stage in signal chains, sending audio to
/// destinations like audio devices (DAC), files, or network streams.
/// They drive the pull-based processing: the signal graph pulls from
/// all sink modules each sample, which triggers recursive processing
/// of their upstream dependencies.
///
/// # Example
///
/// ```rust,ignore
/// use fugue::{Module, SinkModule, MAX_BLOCK};
///
/// struct DacModule {
///     left: [f32; MAX_BLOCK],
///     right: [f32; MAX_BLOCK],
/// }
///
/// impl SinkModule for DacModule {
///     fn sink_block(&self) -> (&[f32], &[f32]) {
///         (&self.left, &self.right)
///     }
/// }
/// ```
pub trait SinkModule: Module {
    /// Returns the collected stereo output blocks after [`Module::process`].
    ///
    /// Both slices are valid for `[..frames]` after processing the block. The
    /// signal graph mixes these into the engine's interleaved output. Mono
    /// sinks return the same buffer for both channels.
    fn sink_block(&self) -> (&[f32], &[f32]);

    /// How many non-finite samples (NaN or ±inf) this sink has replaced
    /// with silence since it was built. The graph sums it over its sinks
    /// into the master meter. Sinks that never see one report zero.
    fn non_finite_samples(&self) -> u64 {
        0
    }
}

/// Helper for validating port names at module construction.
///
/// Returns `Ok(())` if the port name is in the list, `Err` otherwise.
pub fn validate_port(port: &str, valid_ports: &[&str], port_type: &str) -> Result<(), String> {
    if valid_ports.contains(&port) {
        Ok(())
    } else {
        Err(format!(
            "Unknown {} port '{}'. Valid ports: {:?}",
            port_type, port, valid_ports
        ))
    }
}

#[cfg(test)]
mod config_fidelity_tests;
#[cfg(test)]
mod declared_default_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;
