//! The scheduler's controls as a module's surface: `schedule` and `step`.

use super::*;

impl ControlSurface for ControlSchedulerControls {
    fn controls(&self) -> Vec<ControlMeta> {
        vec![
            ControlMeta::string("schedule", SCHEDULE_DESCRIPTION)
                .with_default(self.schedule_json()),
            ControlMeta::number(
                "step",
                "Read-only: current step index (-1 before the first clock edge)",
            )
            .with_range(-1.0, f32::MAX)
            .with_default(self.step() as f32)
            .read_only(),
        ]
    }

    fn get_control(&self, key: &str) -> Result<ControlValue, String> {
        match key {
            "schedule" => Ok(self.schedule_json().into()),
            "step" => Ok((self.step() as f32).into()),
            _ => Err(format!("Unknown control: {}", key)),
        }
    }

    fn control_targets(&self) -> Vec<String> {
        self.target_module_ids()
    }

    fn set_control(&self, key: &str, value: ControlValue) -> Result<(), String> {
        match key {
            "schedule" => self.set_schedule_json(value.as_string()?),
            "step" => Err("Control 'step' is read-only".to_string()),
            _ => Err(format!("Unknown control: {}", key)),
        }
    }

    /// Parses a new schedule and resolves it against `surfaces`, the
    /// directory the write will land in, as the setter resolves it against
    /// the runtime's.
    fn validate_control(
        &self,
        key: &str,
        value: &ControlValue,
        surfaces: &SurfaceMap,
    ) -> Result<(), String> {
        match key {
            "schedule" => {
                let spec = parse_schedule_json(value.as_string()?)?;
                // A scheduler an edit batch is still adding is checked before
                // it is attached, so it does not know its own id yet. Its
                // targets are still checked against `surfaces`; that it does
                // not target itself is checked again once it is attached.
                let own_id = self.own_id();
                resolve_schedule(&spec, own_id.as_deref().unwrap_or(""), surfaces).map(drop)
            }
            "step" => crate::traits::read_only(key),
            _ => Err(format!("Unknown control: {}", key)),
        }
    }

    /// A development aliasing `schedule` hands the payload on itself: this
    /// builds it, resolved through the attached directory.
    #[allow(private_interfaces)]
    fn prepare_payload(
        &self,
        key: &str,
        value: &ControlValue,
    ) -> Option<Result<(Payload, ControlValue), String>> {
        if key != "schedule" {
            return None;
        }
        let prepared = || {
            let spec = parse_schedule_json(value.as_string()?)?;
            let resolved = self
                .resolve_attached(&spec)?
                .ok_or("control_scheduler is not attached")?;
            let schedule = ResolvedSchedule::new(resolved);
            let mut state = self.shared.state.lock().unwrap();
            if state.current.spec == spec {
                state.handed(schedule.id);
            }
            let payload = Payload::owned(Box::new(schedule));
            Ok((payload, spec_json(&spec).into()))
        };
        Some(prepared())
    }

    /// Records a schedule a development hands on next (see
    /// [`Self::prepare_payload`]), or puts back when that is not applied, as
    /// reads report it. It never resolves, and fails only on text that does
    /// not parse.
    fn set_undeclared(&self, key: &str, value: ControlValue) -> Result<(), String> {
        match key {
            "schedule" => {
                let spec = parse_schedule_json(value.as_string()?)?;
                self.shared.state.lock().unwrap().record(spec);
                Ok(())
            }
            _ => self.set_control(key, value),
        }
    }

    #[allow(private_interfaces)]
    fn bind(&self, route: Route, module: &mut dyn Module) {
        self.declared.bind(route, module);
    }

    #[allow(private_interfaces)]
    fn activate(&self, route: Route) {
        self.declared.activate(route);
    }

    fn retire(&self) {
        self.declared.retire();
    }

    fn declares(&self, key: &str) -> bool {
        self.declared.declares(key)
    }

    #[allow(private_interfaces)]
    fn submit(
        &self,
        key: &str,
        value: ControlValue,
        options: &WriteOptions,
    ) -> Result<Queued, String> {
        match key {
            "schedule" => self.submit_schedule_json(value.as_string()?, options),
            _ => self.set_control(key, value).map(|()| Queued::default()),
        }
    }

    #[allow(private_interfaces)]
    fn declaration(&self, key: &str) -> Option<Declaration> {
        self.declared.declaration(key)
    }

    fn narrow(&self, key: &str, range: Option<(f32, f32)>) {
        self.declared.narrow(key, range);
    }

    fn make_range_room(&self) {
        self.declared.make_range_room();
    }

    #[allow(private_interfaces)]
    fn automation(&self, key: &str) -> Option<Automation> {
        self.declared.automation(key)
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}
