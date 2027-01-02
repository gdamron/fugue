//! The unit the signal graph runs.

use super::{rest, ControlMeta, FeedbackCut};
use crate::control_request::{
    local_controls, local_get, local_set, BeatTable, ControlCells, ControlIndex, ControlTable,
    Refusal, RtValue, Timeline,
};
use crate::invention::piece_controls::PieceControls;
use crate::invention::timelines::Enclosure;
use crate::payload::{Payload, Retired};

/// A module: the unit the signal graph runs.
///
/// It processes a **block** of audio frames at a time. Each module owns one
/// pre-allocated buffer per input and output port (sized to
/// [`MAX_BLOCK`](super::MAX_BLOCK)). The signal graph copies upstream output
/// blocks into a module's input buffers, calls [`Module::process`] for the
/// block, then reads the module's output buffers to feed downstream modules.
///
/// Every signal is `f32`: what one means is up to the port it connects to,
/// as a voltage's is in a modular synthesizer.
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
    /// Runs on the audio thread: it must not allocate, free, lock or block.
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

    /// What output `output` holds as the next sample begins, for one that
    /// plays a value the module keeps between samples (a memory's `stored`).
    /// `None`, the default, for any other.
    ///
    /// A loop through a held output runs from what it holds: the loop hears
    /// it as it was before the sample, so what the module takes in is worked
    /// out from the value it is about to replace, on the first sample too
    /// and whatever order the modules are listed in. Outside a loop, or in
    /// one run in chunks of its delays (see [`Module::feedback_cut`]), it is
    /// heard on its own sample, as any output is. Whether an output is held
    /// is fixed for an instance. Read as a topology compiles, and on the
    /// audio thread as each block of a loop starts.
    fn held_output(&self, _output: usize) -> Option<f32> {
        None
    }

    /// Returns the names of all input ports this module accepts.
    ///
    /// Port names should be stable and descriptive (e.g., "frequency",
    /// "gate", "frequency_mod", "level").
    fn inputs(&self) -> &[&str];

    /// Returns the names of all output ports this module provides.
    ///
    /// Port names should be stable and descriptive (e.g., "audio", "trigger", "envelope").
    fn outputs(&self) -> &[&str];

    /// Mutable access to an input port's block buffer. Each input port has a
    /// block of its own: one shared by two would lose the cables of the first.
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
    /// rests at that control's value. `None` lets the port go at once: for
    /// one whose value selects rather than sets (a key, a cell, a tempo), or
    /// whose unconnected meaning no value reaches (a right input that falls
    /// back to the left).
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
    /// included and at any depth, retired a tail since it was built: part
    /// of the render health report. Asked on the audio thread, as
    /// [`Self::development_instances`] is.
    fn tails_retired(&self) -> u64 {
        0
    }

    /// How many development instances in this module, itself included and
    /// at any depth, rested through the last block (see [`rest`]): part of
    /// the render health report. Asked on the audio thread, as
    /// [`Self::development_instances`] is.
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

    /// A piece's own controls, when they are on this module: a write to one
    /// moves settings on others (see `invention::piece_controls`).
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn piece_controls(&self) -> Option<&PieceControls> {
        None
    }

    /// [`Self::piece_controls`], to draw for a direction that fired.
    #[doc(hidden)]
    #[allow(private_interfaces)]
    fn piece_controls_mut(&mut self) -> Option<&mut PieceControls> {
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

    /// The controls this module declares, for using it outside a graph; none
    /// for a module that declares none.
    fn controls(&self) -> Vec<ControlMeta> {
        local_controls(self)
    }

    /// What control `key` holds, for using this module outside a graph: a
    /// choice as its position, a boolean as 0 or 1. A module that declares
    /// none answers `Module has no controls`.
    fn get_control(&self, key: &str) -> Result<f32, String> {
        local_get(self, key)
    }

    /// Sets control `key` at once, for using this module outside a graph.
    /// Takes what [`Module::get_control`] gives, and answers as it does for a
    /// module that declares none.
    fn set_control(&mut self, key: &str, value: f32) -> Result<(), String> {
        local_set(self, key, value)
    }
}
