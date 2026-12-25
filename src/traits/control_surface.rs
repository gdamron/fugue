//! The control side of a module: what its controls are and hold, and
//! writes to them.

use super::{
    check_listed_control, exact_number, ControlMeta, ControlSurfaceMap, ControlValue, Module,
};
use crate::control_request::{Automation, RtValue};
use crate::invention::declared::{Declaration, Queued, Route, WriteOptions};
use crate::payload::Payload;

/// A module's controls, shared with control threads while the module
/// itself runs on the audio thread. Every method is for control threads
/// unless it says otherwise: it may lock and allocate.
pub trait ControlSurface: Send + Sync {
    /// Every control clients see, with the value each holds now.
    fn controls(&self) -> Vec<ControlMeta>;

    /// The value control `key` holds, or why it cannot be read.
    fn get_control(&self, key: &str) -> Result<ControlValue, String>;

    /// Writes `value` to control `key`, or says why it is refused. A
    /// running module takes a declared control's write at its next block.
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

    /// The range a number written to `key` is held within: what the piece
    /// narrows it to, else as its module clamps it when the write applies,
    /// or `None` for a control that
    /// holds whatever finite number it is given (a clock's tempo, say).
    /// It can be wider than the range [`Self::controls`] lists for editors:
    /// an oscillator lists 20 to 20000 Hz but plays a 5 Hz write. Control
    /// thread.
    #[doc(hidden)]
    fn held_range(&self, key: &str) -> Option<(f32, f32)> {
        let found = self.declaration(key)?;
        found.narrowed.or(found.decl.clamp)
    }

    /// Narrows number control `key` to `range`, within the range its module
    /// declares, or lifts what narrows it: every writer's number is then
    /// held within it, and [`Self::controls`] and [`Self::held_range`] give
    /// it. What the control holds stays, for the caller to write again. An
    /// undeclared control ignores it. Control thread.
    #[doc(hidden)]
    fn narrow(&self, key: &str, range: Option<(f32, f32)>) {
        let _ = (key, range);
    }

    /// Makes the room [`Self::narrow`] needs, once, changing no range: the
    /// audio thread, which may not allocate, narrows a running module's
    /// controls as a reload installs. Control thread.
    #[doc(hidden)]
    fn make_range_room(&self) {}

    /// Whether every check a batch makes of a write here reads the same on
    /// any instance built alike, whatever values it holds: the controls it
    /// lists (keys and kinds), what each write takes, the range it holds a
    /// number in, and which keys are events, whole numbers or parts are
    /// all fixed when it is built, but for what the piece narrows a control
    /// to (see [`Self::narrow`]), and no write changes what another may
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

    /// Coerces `value` to `key`'s declared kind via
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
