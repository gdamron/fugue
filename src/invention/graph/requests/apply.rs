//! Applying one write to a module: a request that is due, or an offline
//! render's write, made at once.

use crate::control_request::{
    admits_hold, apply_declared, take_automation, take_hold, ControlIndex, ControlTarget, Outcome,
    Rank, Refusal, RequestValue, RtValue, Standing,
};
use crate::invention::graph::SignalGraph;
use crate::payload::{Payload, Retirer};
use crate::Module;

impl SignalGraph {
    /// Applies a request of `standing` (none for an event) as
    /// [`Self::apply_request`] does, unless a higher-ranked write due at or
    /// after its due sample holds its control: then it reports what it
    /// lost as and changes nothing (a payload is retired). Once applied,
    /// it holds the control (see `crate::control_request::hold`).
    /// Allocation-, free- and lock-free.
    pub(in crate::invention::graph) fn apply_ranked(
        &mut self,
        target: &ControlTarget,
        standing: Option<Standing>,
        value: RequestValue,
        retirer: &mut Retirer,
    ) -> Result<(), Outcome> {
        // Only a timed edit reaches here as an edit: it lands.
        if let RequestValue::Edit(payload) = value {
            return self.take_timed_edit(payload, retirer);
        }
        let index = target.module_idx;
        if let (Some(standing), Some((_, instance))) = (standing, self.modules.get_index(index)) {
            if let Err(lost) = admits_hold(instance.module(), target.control, standing) {
                if let RequestValue::Payload(payload) = value {
                    retirer.retire(payload);
                }
                return Err(lost);
            }
        }
        self.apply_request(target.module_idx, target.control, value, retirer)?;
        if let (Some(standing), Some((_, instance))) = (standing, self.modules.get_index(index)) {
            take_hold(instance.module(), target.control, standing);
        }
        Ok(())
    }

    /// Applies `value` to `control` of the module at `module_idx`, under
    /// `PendingStore::apply_due`'s contract: a value through the module's
    /// [`apply`](crate::Module::apply), publishing what the control then
    /// holds (see [`apply_declared`]); a payload through its
    /// [`apply_payload`](crate::Module::apply_payload), retiring whichever
    /// value it does not keep. A test's hook replaces all of it.
    pub(in crate::invention::graph) fn apply_request(
        &mut self,
        module_idx: usize,
        control: ControlIndex,
        value: RequestValue,
        retirer: &mut Retirer,
    ) -> Result<(), Refusal> {
        #[cfg(test)]
        if let Some(hook) = self.request_hook {
            return hook(self, module_idx, control, value, retirer);
        }
        match value {
            RequestValue::Value(value) => {
                let (_, instance) = self
                    .modules
                    .get_index_mut(module_idx)
                    .ok_or(Refusal::TargetGone)?;
                // Automation still waiting was written before this sample.
                take_automation(instance.module_mut());
                apply_declared(instance.module_mut(), control, value)?;
                self.move_settings(module_idx, control)
            }
            RequestValue::Payload(payload) => {
                let Some((_, instance)) = self.modules.get_index_mut(module_idx) else {
                    retirer.retire(payload);
                    return Err(Refusal::TargetGone);
                };
                // Automation still waiting was written before this sample,
                // and a payload may rewrite what it wrote.
                take_automation(instance.module_mut());
                match instance.module_mut().apply_payload(control, payload) {
                    Ok(replaced) => {
                        retirer.retire(replaced);
                        Ok(())
                    }
                    Err((refusal, payload)) => {
                        retirer.retire(payload);
                        Err(refusal)
                    }
                }
            }
            // An edit is installed by the drain, or lands through
            // `apply_ranked`; never applied.
            RequestValue::Edit(payload) => {
                retirer.retire(payload);
                Err(Refusal::Unsupported)
            }
        }
    }

    /// Whether a write of `rank` to declared control `control` of module
    /// `module_id` would take it now, as [`Self::apply_control`] weighs it
    /// (true for a module not in the graph, which that refuses). A front
    /// door whose write has effects of its own asks first, so one that
    /// loses has none.
    pub(crate) fn admits(&self, module_id: &str, control: ControlIndex, rank: Rank) -> bool {
        let standing = Standing {
            rank,
            due: self.current_sample,
        };
        (self.modules.get(module_id))
            .is_none_or(|instance| admits_hold(instance.module(), control, standing).is_ok())
    }

    /// Applies `value` to declared control `control` of module `module_id`
    /// at once: an offline render's control write of `rank`, made under the
    /// lock its renders take (see [`crate::invention::declared::Route`]).
    /// As a request does, it holds the control against lower ranks, and
    /// loses to a higher rank's write at this sample: then nothing applies
    /// and it returns `false`.
    pub(crate) fn apply_control(
        &mut self,
        module_id: &str,
        control: ControlIndex,
        value: RtValue,
        rank: Rank,
    ) -> Result<bool, Refusal> {
        let standing = Standing {
            rank,
            due: self.current_sample,
        };
        let applied = self.apply_held(module_id, control, standing, |module| {
            apply_declared(module, control, value)
        })?;
        if let (true, Some(module_idx)) = (applied, self.modules.get_index_of(module_id)) {
            self.move_settings(module_idx, control)?;
            self.settle_direct(module_idx, control);
        }
        Ok(applied)
    }

    /// Has the module `module_id` take a write of `standing` to `control`
    /// through `apply`, holding the control from then on; `false`, with
    /// nothing applied, when a higher rank holds it.
    fn apply_held(
        &mut self,
        module_id: &str,
        control: ControlIndex,
        standing: Standing,
        apply: impl FnOnce(&mut dyn Module) -> Result<(), Refusal>,
    ) -> Result<bool, Refusal> {
        let instance = self.modules.get_mut(module_id).ok_or(Refusal::TargetGone)?;
        if admits_hold(instance.module(), control, standing).is_err() {
            return Ok(false);
        }
        take_automation(instance.module_mut());
        apply(instance.module_mut())?;
        take_hold(instance.module(), control, standing);
        Ok(true)
    }

    /// [`Self::apply_control`] for a write due at sample `due`, which it
    /// holds from, as a request applied late does: a replayed request. It
    /// always applies: the log holds only writes that won their control when
    /// they were played.
    pub(crate) fn apply_control_due(
        &mut self,
        module_id: &str,
        control: ControlIndex,
        value: RtValue,
        due: u64,
    ) -> Result<(), Refusal> {
        let (module_idx, _, instance) =
            (self.modules.get_full_mut(module_id)).ok_or(Refusal::TargetGone)?;
        take_automation(instance.module_mut());
        apply_declared(instance.module_mut(), control, value)?;
        take_hold(instance.module(), control, Standing::user(due));
        self.move_settings(module_idx, control)?;
        self.settle_direct(module_idx, control);
        Ok(())
    }

    /// Keeps `payload` as declared payload control `control` of module
    /// `module_id` at once, as [`Self::apply_control`] applies a value of
    /// `rank`, holding it, or losing, as that does: from the sample it was
    /// `due` at, when earlier, as a request applied late does. Control
    /// thread: the value it replaces, or a payload refused or lost, is
    /// dropped here.
    pub(crate) fn apply_payload(
        &mut self,
        module_id: &str,
        control: ControlIndex,
        payload: Payload,
        (rank, due): (Rank, Option<u64>),
    ) -> Result<bool, Refusal> {
        let now = self.current_sample;
        let standing = Standing {
            rank,
            due: due.map_or(now, |due| due.min(now)),
        };
        self.apply_held(module_id, control, standing, |module| {
            let applied = module.apply_payload(control, payload);
            applied.map(drop).map_err(|(refusal, _)| refusal)
        })
    }

    /// Has every module finish the late events applied to it, before any
    /// write due after them applies (see `PendingStore::apply_due`).
    pub(crate) fn finish_events(&mut self) {
        for (_, instance) in self.modules.iter_mut() {
            instance.module_mut().finish_events();
        }
    }

    /// Whether `control` of module `module_id` is declared an event.
    pub(crate) fn is_event(&self, module_id: &str, control: ControlIndex) -> bool {
        let module = self
            .modules
            .get(module_id)
            .map(|instance| instance.module());
        let decl = module.and_then(|module| module.declared()?.0.decl(control));
        decl.is_some_and(|(decl, _)| decl.event)
    }
}
