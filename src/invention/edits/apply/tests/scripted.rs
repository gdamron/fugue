//! A test module whose builds follow a script: pass, fail, hide its control,
//! or run a hook (another edit landing mid-batch, say). The builds that play
//! and the throwaway ones a batch is checked with each follow their own. It
//! also logs every control write it receives, and refuses them all when its
//! config carries an `error`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use crate::{ControlMeta, ControlSurface, ControlValue, ModuleRegistry};

/// The scripted module's type name.
pub(crate) const SCRIPTED: &str = "scripted";

/// What one build does. Builds without a step pass, so the steps queued are
/// taken by the first builds of their kind.
pub(crate) enum Step {
    /// Fails to build.
    Fail,
    /// Builds a module whose `level` control cannot be read or listed, so a
    /// schedule targeting it does not resolve.
    Hide,
    /// Runs the hook, then builds normally.
    Run(Box<dyn FnOnce() + Send>),
    /// Builds a module that refuses every write with this reason, though its
    /// config does not say so: a running module that has drifted from the
    /// document it was built from.
    Refuse(String),
}

/// The factory, shared with the test that scripts it.
#[derive(Clone, Default)]
pub(crate) struct Scripted {
    real: Arc<Mutex<VecDeque<Step>>>,
    checking: Arc<Mutex<VecDeque<Step>>>,
    writes: Arc<Mutex<Vec<(String, ControlValue)>>>,
    builds: Arc<Mutex<usize>>,
    refusing: Arc<Mutex<Option<String>>>,
}

impl Scripted {
    /// Queues what the next unscripted build of a module to play does.
    pub(crate) fn when_built(&self, step: Step) {
        self.real.lock().unwrap().push_back(step);
    }

    /// Queues what the next unscripted build only checking a batch does.
    pub(crate) fn when_checked(&self, step: Step) {
        self.checking.lock().unwrap().push_back(step);
    }

    /// Makes every instance, built or to be built, refuse writes with this
    /// reason when they are made, though they still pass every check.
    pub(crate) fn refuse_writes(&self, reason: &str) {
        *self.refusing.lock().unwrap() = Some(reason.to_string());
    }

    /// Every control write any instance received, in order.
    pub(crate) fn writes(&self) -> Vec<(String, ControlValue)> {
        self.writes.lock().unwrap().clone()
    }

    /// Modules built to play so far, not the throwaway ones.
    pub(crate) fn builds(&self) -> usize {
        *self.builds.lock().unwrap()
    }

    /// The default registry with this factory registered.
    pub(crate) fn registry(&self) -> ModuleRegistry {
        let mut registry = ModuleRegistry::default();
        registry.register(self.clone());
        registry
    }

    /// Builds as `step` says.
    fn build_as(
        &self,
        step: Option<Step>,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<crate::ModuleBuildResult, Box<dyn std::error::Error>> {
        let mut refusal = config
            .get("error")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let hidden = match step {
            Some(Step::Fail) => return Err("scripted build failure".into()),
            Some(Step::Hide) => true,
            Some(Step::Run(hook)) => {
                hook();
                false
            }
            Some(Step::Refuse(reason)) => {
                refusal = Some(reason);
                false
            }
            None => false,
        };
        // Any port-less module will do; only the surface matters here.
        let module = ModuleRegistry::default()
            .build("code", sample_rate, &serde_json::json!({}))?
            .module;
        let level = config.get("level").and_then(|v| v.as_f64()).unwrap_or(0.0);
        Ok(crate::ModuleBuildResult {
            module,
            handles: Vec::new(),
            control_surface: Some(Arc::new(Controls {
                level: Mutex::new(level as f32),
                hidden,
                refusal,
                refusing: self.refusing.clone(),
                writes: self.writes.clone(),
            })),
            sink: None,
        })
    }
}

struct Controls {
    level: Mutex<f32>,
    hidden: bool,
    refusal: Option<String>,
    refusing: Arc<Mutex<Option<String>>>,
    writes: Arc<Mutex<Vec<(String, ControlValue)>>>,
}

impl ControlSurface for Controls {
    fn controls(&self) -> Vec<ControlMeta> {
        if self.hidden {
            return Vec::new();
        }
        vec![ControlMeta::number("level", "Level")]
    }

    fn get_control(&self, key: &str) -> Result<ControlValue, String> {
        match key {
            "level" if !self.hidden => Ok(ControlValue::Number(*self.level.lock().unwrap())),
            _ => Err(format!("Unknown control: {key}")),
        }
    }

    /// Refuses what the setter refuses: every write when the module was
    /// built to refuse them, and anything but a number for `level`.
    fn validate_control(
        &self,
        key: &str,
        value: &ControlValue,
        _surfaces: &crate::traits::ControlSurfaceMap,
    ) -> Result<(), String> {
        if let Some(refusal) = &self.refusal {
            return Err(refusal.clone());
        }
        match key {
            "level" if !self.hidden => value.as_number().map(drop),
            _ => Err(format!("Unknown control: {key}")),
        }
    }

    fn set_control(&self, key: &str, value: ControlValue) -> Result<(), String> {
        self.writes
            .lock()
            .unwrap()
            .push((key.to_string(), value.clone()));
        if let Some(refusal) = self
            .refusal
            .clone()
            .or_else(|| self.refusing.lock().unwrap().clone())
        {
            return Err(refusal);
        }
        *self.level.lock().unwrap() = value.as_number()?;
        Ok(())
    }
}

impl crate::ModuleFactory for Scripted {
    fn type_id(&self) -> &'static str {
        SCRIPTED
    }

    fn config_keys(&self) -> &'static [crate::module_config::ConfigKey] {
        const {
            &[
                crate::module_config::ConfigKey::float("level"),
                crate::module_config::ConfigKey::text("error"),
            ]
        }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<crate::ModuleBuildResult, Box<dyn std::error::Error>> {
        *self.builds.lock().unwrap() += 1;
        let step = self.real.lock().unwrap().pop_front();
        self.build_as(step, sample_rate, config)
    }

    fn build_for_inspection(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<crate::ModuleBuildResult, Box<dyn std::error::Error>> {
        let step = self.checking.lock().unwrap().pop_front();
        self.build_as(step, sample_rate, config)
    }
}
