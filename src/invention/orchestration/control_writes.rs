//! Control writes: how each is coerced, submitted, recorded and announced.

use std::sync::MutexGuard;

use super::{ControlAck, RuntimeSnapshot};
use crate::control_request::Source;
use crate::invention::declared::{Queued, WriteOptions};
use crate::invention::publish::{Authoring, LiveGraph};
use crate::invention::runtime::{control_timing, GraphCommandError};
use crate::rpc::non_finite_refusal;
use crate::{ControlValue, ControlWriteIntent, RpcEvent, RpcEventPayload};

impl RuntimeSnapshot {
    /// Sets the current value of a module control as an *authoring* change:
    /// records it in the retained document so it survives a save/rebuild, and
    /// announces it as a [`RpcEventPayload::ControlChanged`] carrying the
    /// *applied* value once it applies.
    ///
    /// Equivalent to [`Self::set_control_with_intent`] with
    /// [`ControlWriteIntent::Author`].
    pub fn set_control(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
    ) -> Result<(), GraphCommandError> {
        self.set_control_with_intent(module_id, key, value, ControlWriteIntent::Author)
    }

    /// Sets a module control, recording it in the retained document only when
    /// the write is meant as the module's new starting state.
    ///
    /// This is the choke point for externally-initiated control writes — RPC
    /// commands, conducting scripts, and agents — so an observer sees every one
    /// of them that applies as a `ControlChanged` event regardless of intent.
    /// A write applied as it was made is announced now; one submitted as a
    /// request once it applies, naming the request, the next time this or
    /// [`Self::announce_applied`] runs. One that never applies (superseded,
    /// overridden, refused) is never announced. What intent changes is
    /// whether the value is *authored*: a [`ControlWriteIntent::Perform`]
    /// write is a live gesture that must neither land in a saved document
    /// nor advance the daemon's revision, so a scheduler running at musical
    /// rate cannot make every peer's structural edit stale.
    ///
    /// Every write is coerced to the control's declared kind first. A write
    /// whose value is a number that is not finite after coercion (NaN, an
    /// infinity, or a value too large for an `f32`; for a number control this
    /// includes the strings `"NaN"`, `"inf"` and `"1e39"`) is refused as
    /// [`GraphCommandError::ControlError`] before it reaches the module or the
    /// document: neither changes and no event is emitted. A string control
    /// coerces such a number to text (`"NaN"`) and accepts it. A document
    /// cannot hold a non-finite number (JSON would record `null`), and DSP
    /// code fed one goes silent or blasts noise.
    ///
    /// Internal writes that must stay silent go around this: a reload or an
    /// `ApplyEdits` commit writes surviving modules with
    /// [`Self::set_control_transient`] (its retained document already holds
    /// the values), and takes back a write that failed with
    /// `RuntimeState::restore_authored_control`.
    ///
    /// A note played by hand (a `note_player`'s or `sample_instrument`'s
    /// `note_on`, a `sample_kit`'s `play`) while the piece is paused is
    /// dropped, and refused as [`GraphCommandError::Paused`].
    pub fn set_control_with_intent(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        intent: ControlWriteIntent,
    ) -> Result<(), GraphCommandError> {
        let options = WriteOptions::performed(Source::User);
        self.submit_control(module_id, key, value, intent, options)
            .map(drop)
    }

    /// Submits a control write as [`Self::set_control_with_intent`] does,
    /// for a front door that says who it is and how the write ranks
    /// (`options`; whether it is authored comes from `intent`), and tells it
    /// what was taken: the value as coerced and the request it was submitted
    /// as, when it was one.
    pub(crate) fn submit_control(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        intent: ControlWriteIntent,
        options: WriteOptions,
    ) -> Result<ControlAck, GraphCommandError> {
        let options = options.performing().announcing();
        // An event (a clock's reset) fires; there is no state to author.
        let ack = if intent.is_authoring() && !self.is_event(module_id, key) {
            self.set_control_recorded(module_id, key, value, &options)?
        } else {
            let ack = self.set_control_performed(module_id, key, value, &options)?;
            // A script plays its values again as it runs; an event holds
            // none, but one of the piece's directions changes others.
            if !ack.lost && options.source != Source::Script {
                let mut state = self.state.lock().unwrap();
                match self.is_event(module_id, key) {
                    true if ack.value == ControlValue::Bool(true) => {
                        state.mark_fired(module_id, key)
                    }
                    true => {}
                    false => state.mark_performed(module_id, key),
                }
            }
            ack
        };
        // Those that applied earlier go first.
        self.announce_applied();
        // One submitted as a request is announced once it applies, maybe
        // already. One travelling in a publication applies with it, at the
        // next block unless the stream stalls, and is announced now.
        if ack.request.is_none() && !ack.lost {
            self.emit_control_changed(module_id, key, ack.value.clone(), None);
        }
        Ok(ack)
    }

    /// Announces each front door's write that applied since the last call
    /// as a `ControlChanged` event naming its request (see
    /// [`Self::set_control_with_intent`]), and each timed one that settled,
    /// however it did, as a `ControlRequestSettled` event after it. A host
    /// calls it now and then, so a write that applied after its reply is
    /// announced. Offline, every write was announced as it was made.
    pub fn announce_applied(&self) {
        let Some(live) = &self.live else {
            return;
        };
        for applied in live.take_announcements() {
            let settled = control_timing::settled(&applied);
            if applied.applied() {
                let (module_id, key) = (&applied.module_id, &applied.key);
                let request = Some(applied.request.0.to_string());
                self.emit_control_changed(module_id, key, applied.value, request);
            }
            if let Some(settled) = settled {
                self.emit(RpcEventPayload::ControlRequestSettled(settled));
            }
        }
    }

    /// Coerces and applies a control write without recording it in the
    /// retained document, returning the applied (coerced) value.
    ///
    /// The performance counterpart to [`Self::set_control_recorded`]: same
    /// coercion, same live effect, but the authored document is untouched.
    /// Distinct from [`Self::set_control_transient`], which additionally skips
    /// coercion because its callers are internal telemetry writes that already
    /// carry the right type.
    fn set_control_performed(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
    ) -> Result<ControlAck, GraphCommandError> {
        let value = self.coerced(module_id, key, value)?;
        let (load, _) = self.asset_to_load((module_id, key), &value)?;
        let queued = self.submit_transient(module_id, key, load, options)?;
        Ok(ControlAck::new(value, &queued))
    }

    /// Coerces and submits an authored control write without emitting an
    /// event, returning the coerced value and the request it was submitted
    /// as: the authored half of [`Self::set_control_with_intent`], which
    /// emits the event. The write is recorded into the retained document and
    /// the module's stored config (see `RuntimeState::record_authored_control`)
    /// once it applies, which may be after this returns.
    pub(crate) fn set_control_recorded(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
    ) -> Result<ControlAck, GraphCommandError> {
        if self.is_part(module_id, key) {
            return self.set_part_recorded(module_id, key, value, options);
        }
        self.record_control(module_id, key, value, options, None)
    }

    /// [`Self::set_control_recorded`] of a control, taking the authoring
    /// turn unless `turn` holds it already.
    fn record_control(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
        turn: Option<MutexGuard<'_, ()>>,
    ) -> Result<ControlAck, GraphCommandError> {
        // Coerce to the control's declared kind before applying and recording,
        // so a stringified write lands and the retained document stays typed.
        // set_control_transient stays uncoerced: its callers are
        // internal telemetry writes that already carry the right type.
        let value = self.coerced(module_id, key, value)?;
        let (load, origin) = self.asset_to_load((module_id, key), &value)?;
        let authoring = Authoring {
            value,
            origin,
            safe: None,
            then: Vec::new(),
            own: None,
            timed: options.time.is_some(),
            chained: false,
        };
        let options = options.authored_as(&authoring);
        let control = (module_id, key);
        let queued = match &self.live {
            Some(live) => {
                let _authoring = turn.unwrap_or_else(|| live.authoring());
                self.record_live(live, control, load, &authoring, &options)?
            }
            None => self.record_offline(control, load, &authoring, &options)?,
        };
        Ok(ControlAck::new(authoring.value, &queued))
    }

    /// Submits an authored write to the live graph, the caller holding the
    /// authoring turn: authored writers take turns, so the last submitted is
    /// the last recorded.
    ///
    /// One submitted as a request is recorded in the document once it
    /// applies, in the order the audio thread applied it (see
    /// `publish::authored`): one refused, lost to a higher rank or replaced
    /// at its sample is never recorded. One applied as it was made (an
    /// undeclared control, a schedule travelling in a publication) is
    /// recorded now. A timed edit waiting that rebuilds or removes the
    /// module is cancelled; one already landed is adopted first, so the
    /// write goes to the module playing.
    fn record_live(
        &self,
        live: &LiveGraph,
        (module_id, key): (&str, &str),
        load: ControlValue,
        authoring: &Authoring,
        options: &WriteOptions,
    ) -> Result<Queued, GraphCommandError> {
        live.adopt_landed();
        let queued = self.submit_transient(module_id, key, load, options)?;
        // A timed write is ordered against a timed edit by when each
        // applies, not reconciled with it (see `publish::timed_write`).
        if !authoring.timed {
            let now = queued.id.is_none().then_some(authoring);
            live.reconcile_authored((module_id, key), queued.safe, now);
        } else if queued.id.is_some() {
            // Only a write that entered the queue, not one already lost.
            live.reconcile_timed_payload((module_id, key));
        }
        Ok(queued)
    }

    /// Makes an authored write offline. An untimed one applies as it is
    /// made, unless it lost, and is recorded now, after the timed ones that
    /// applied before it; a timed one carries its value, recorded once its
    /// render settles it (see `render::timed_writes`).
    fn record_offline(
        &self,
        (module_id, key): (&str, &str),
        load: ControlValue,
        authoring: &Authoring,
        options: &WriteOptions,
    ) -> Result<Queued, GraphCommandError> {
        if authoring.timed {
            // Those applied before it are taken first, so no more wait to be
            // recorded than may wait to apply.
            self.settle_offline_authored();
        }
        // Authored, so it is kept over a timed edit that writes the control
        // as it lands (see `publish::offline_chain`).
        let queued = self.submit_transient(module_id, key, load, options)?;
        if !authoring.timed {
            // One kept over the timed edit, or lost, leaves it waiting.
            let spared = queued.safe.is_some() || queued.lost;
            self.reconcile_offline_edit((module_id, key), spared);
        } else if queued.id.is_some() {
            // Only a write that entered the queue, not one already lost.
            self.reconcile_offline_payload((module_id, key));
        }
        if queued.id.is_none() && !queued.lost {
            self.settle_offline_authored();
            let mut state = self.state.lock().unwrap();
            state.record_authored_write(module_id, key, &authoring.value);
        }
        Ok(queued)
    }

    /// An authored write to part `key` of `module_id` (a cell of a bank),
    /// made and recorded as the write of the whole it builds. From reading
    /// the whole to writing it, this writer holds the authoring turn, so no
    /// other authored write lands between, and the surface's part turn, so
    /// no performed part write does; landed timed edits are adopted first,
    /// so the whole read is the one the module playing holds.
    fn set_part_recorded(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
    ) -> Result<ControlAck, GraphCommandError> {
        let refused = |reason: String| {
            GraphCommandError::ControlError(format!("{module_id}.{key}: {reason}"))
        };
        let turn = self.live.as_ref().map(|live| {
            let turn = live.authoring();
            live.adopt_landed();
            turn
        });
        let surface = self
            .control_surfaces
            .lock()
            .unwrap()
            .get(module_id)
            .cloned();
        let surface = surface.ok_or_else(|| refused("the module has no controls".into()))?;
        let _parts = surface.part_turn();
        if options.time.is_some() {
            return Err(refused(
                "a part is written now; a timed write to it is refused".into(),
            ));
        }
        let whole = surface.whole_write(key, &value);
        let (whole_key, whole_value) = whole
            .unwrap_or_else(|| Err("no part".into()))
            .map_err(refused)?;
        self.record_control(module_id, &whole_key, whole_value, options, turn)
    }

    /// Whether `key` of `module_id` is a part of another control.
    fn is_part(&self, module_id: &str, key: &str) -> bool {
        let surfaces = self.control_surfaces.lock().unwrap();
        (surfaces
            .get(module_id)
            .and_then(|surface| surface.declaration(key)))
        .is_some_and(|declaration| declaration.decl.part.is_some())
    }

    /// Whether `key` of `module_id` is a declared event control.
    pub(crate) fn is_event(&self, module_id: &str, key: &str) -> bool {
        let surfaces = self.control_surfaces.lock().unwrap();
        surfaces
            .get(module_id)
            .and_then(|surface| surface.declaration(key))
            .is_some_and(|declaration| declaration.decl.event)
    }

    /// Coerces a value to the control's declared kind, leaving it untouched
    /// when the module is unknown (the write itself then reports the error).
    ///
    /// Refuses a number that is not finite once coerced, with the same message
    /// the edit path gives, so no live write can hand one to a module setter
    /// or record it in the document.
    fn coerced(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
    ) -> Result<ControlValue, GraphCommandError> {
        let value = {
            let controls = self.control_surfaces.lock().unwrap();
            match controls.get(module_id) {
                Some(surface) => surface.coerce_value(key, value),
                None => return Ok(value),
            }
        };
        match non_finite_refusal(module_id, key, &value) {
            Some(message) => Err(GraphCommandError::ControlError(message)),
            None => Ok(value),
        }
    }

    /// Announces an applied control change to the installed event sink, if
    /// any, naming the request it applied as.
    pub(crate) fn emit_control_changed(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        request: Option<String>,
    ) {
        self.emit(RpcEventPayload::ControlChanged {
            module_id: module_id.to_string(),
            key: key.to_string(),
            value,
            request,
        });
    }

    /// Emits `payload` to the installed event sink, if any.
    fn emit(&self, payload: RpcEventPayload) {
        // Clone the sink out under the lock, then release it before emitting so
        // a sink implementation can never re-enter this slot while we hold it.
        let sink = self.event_sink.lock().unwrap().clone();
        if let Some(sink) = sink {
            sink.emit(RpcEvent::new(payload));
        }
    }

    /// Sets a control without recording it in the retained document. For
    /// runtime telemetry controls (`status`, `last_error`, agent history)
    /// that describe live activity rather than authored configuration —
    /// they must not end up in a saved invention file.
    pub fn set_control_transient(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
    ) -> Result<(), GraphCommandError> {
        self.submit_transient(module_id, key, value, &WriteOptions::default())
            .map(drop)
    }

    /// Makes a write as [`Self::set_control_transient`] does, submitted
    /// with `options`, saying what it saw as it was queued (see
    /// `declared::Queued`).
    pub(crate) fn submit_transient(
        &self,
        module_id: &str,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
    ) -> Result<Queued, GraphCommandError> {
        // Invoke outside the directory lock: a scheduler's `schedule` write
        // re-resolves its targets against this same directory.
        let surface = {
            let controls = self.control_surfaces.lock().unwrap();
            controls
                .get(module_id)
                .cloned()
                .ok_or_else(|| GraphCommandError::UnknownModule(module_id.to_string()))?
        };
        // Undeclared host state is written at once (whichever surface
        // writes it), so it cannot wait for a time.
        if options.time.is_some() && surface.writes_undeclared(key) {
            return Err(GraphCommandError::ControlError(format!(
                "Control '{key}' of '{module_id}' cannot be timed: it reaches undeclared host state, written at once"
            )));
        }
        let now = options.time.is_none();
        let by_hand = || (surface.declaration(key)).is_some_and(|d| d.decl.only_while_playing);
        if now && by_hand() && self.state.lock().unwrap().paused {
            return Err(GraphCommandError::Paused(format!("{module_id}.{key}")));
        }
        let queued = surface
            .submit(key, value, options)
            .map_err(GraphCommandError::ControlError)?;
        // A declared control's write is a request, and logged; any other
        // reaches its module directly, as does one to a development's
        // undeclared aliases beside its declared part.
        let unlogged = surface.writes_undeclared(key) && !queued.lost;
        if let Some(live) = self.live.as_ref().filter(|_| unlogged) {
            live.note_unlogged();
        }
        Ok(queued)
    }
}
