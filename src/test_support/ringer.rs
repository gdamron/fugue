//! A test module that rings down (see `crate::invention::development::rest::retire`),
//! built by [`RingerFactory`] as type `ringer`: what reaches its input `in`
//! sets a level that falls by `decay` every frame, and it plays that level.
//! Its tail is held for `hold` frames, and can be cleared unless `clearable`
//! is false. At level 0 with nothing in, it is still and silent.

use crate::traits::rest::{Cleared, InputBounds, Ports, Skip, Tail};
use crate::{GraphModule, Module, ModuleBuildResult, ModuleFactory, MAX_BLOCK};

/// `in`, by bit.
const IN: Ports = 1;

pub(crate) struct Ringer {
    decay: f32,
    hold: u64,
    clearable: bool,
    level: f32,
    /// The loudest it played since it last woke.
    peak: f32,
    /// The loudest it played through the last block.
    loudest: f32,
    fed: bool,
    input: [f32; MAX_BLOCK],
    out: [f32; MAX_BLOCK],
}

pub(crate) struct RingerFactory;

impl ModuleFactory for RingerFactory {
    fn type_id(&self) -> &'static str {
        "ringer"
    }

    fn config_keys(&self) -> &'static [crate::module_config::ConfigKey] {
        const {
            &[
                crate::module_config::ConfigKey::float("decay"),
                crate::module_config::ConfigKey::float("hold"),
                crate::module_config::ConfigKey::boolean("clearable"),
            ]
        }
    }

    fn build(
        &self,
        _sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let number = |key: &str, default: f64| {
            (config.get(key))
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(default)
        };
        let clearable = (config.get("clearable"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let ringer = Ringer {
            decay: number("decay", 0.999) as f32,
            hold: number("hold", 2400.0) as u64,
            clearable,
            level: 0.0,
            peak: 0.0,
            loudest: 0.0,
            fed: false,
            input: [0.0; MAX_BLOCK],
            out: [0.0; MAX_BLOCK],
        };
        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(ringer)),
            handles: Vec::new(),
            control_surface: None,
            sink: None,
        })
    }
}

impl Module for Ringer {
    fn name(&self) -> &str {
        "Ringer"
    }

    fn process(&mut self, frames: usize) -> bool {
        self.loudest = 0.0;
        self.fed = false;
        for i in 0..frames {
            let x = self.input[i];
            if x != 0.0 {
                self.fed = true;
                self.level = self.level.max(x.abs());
            }
            self.out[i] = self.level;
            self.loudest = self.loudest.max(self.level);
            self.peak = self.peak.max(self.level);
            self.level *= self.decay;
            if self.level < f32::MIN_POSITIVE {
                self.level = 0.0;
            }
        }
        if self.level == 0.0 && !self.fed {
            self.peak = 0.0;
        }
        true
    }

    fn inputs(&self) -> &[&str] {
        &["in"]
    }

    fn outputs(&self) -> &[&str] {
        &["out"]
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        &mut self.input
    }

    fn output_block(&self, _index: usize) -> &[f32] {
        &self.out
    }

    fn set_input(&mut self, _port: &str, value: f32) -> Result<(), String> {
        self.input.fill(value);
        Ok(())
    }

    fn get_output(&self, _port: &str) -> Result<f32, String> {
        Ok(self.out[0])
    }

    fn silent_while(&self, _output: usize) -> Option<Ports> {
        (self.level == 0.0 && self.loudest == 0.0).then_some(IN)
    }

    fn skip(&self, _inputs: &dyn InputBounds) -> Skip {
        match self.level == 0.0 {
            true => Skip::Still(IN),
            false => Skip::Never,
        }
    }

    fn rings_down(&self) -> bool {
        true
    }

    fn tail(&self) -> Option<Tail> {
        if self.level == 0.0 && self.loudest == 0.0 {
            return None;
        }
        let level = match self.peak > 0.0 {
            true => self.loudest / self.peak,
            false => f32::INFINITY,
        };
        let cleared = Cleared {
            skip: Skip::Still(IN),
            silent_while: Some(IN),
        };
        Some(Tail {
            level,
            peak: self.peak,
            fed: self.fed,
            hold: self.hold,
            cleared: self.clearable.then_some(cleared),
        })
    }

    fn retire(&mut self) {
        self.level = 0.0;
        self.peak = 0.0;
    }
}
