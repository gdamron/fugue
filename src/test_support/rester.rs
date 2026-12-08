//! A test module that says what resting asks of it (see
//! `crate::invention::development::rest`), built by [`ResterFactory`] as
//! type `rester`, its `kind` configured:
//!
//! - `gate`: plays its input `in`, keeping nothing; silent while it is.
//! - `count`: a sawtooth of period 97 frames at its declared `rate`, kept
//!   as a frame count, so it moves on exactly; silent at rate 0.
//! - `times`: plays `a` times `b`, keeping nothing; silent while `b` is.
//! - `smooth`: a one-pole smoother of `in` that settles in 512 frames.
//! - `plain`: plays its input, and says nothing.

use std::sync::Arc;

use crate::control_request::{
    ControlCells, ControlDecl, ControlIndex, ControlTable, DeclKind, Refusal, RtValue,
};
use crate::invention::declared::DeclaredSurface;
use crate::traits::rest::{InputBounds, Ports, Skip};
use crate::{GraphModule, Module, ModuleBuildResult, ModuleFactory, MAX_BLOCK};

const RATE: ControlIndex = ControlIndex(0);

const DECLS: &[ControlDecl] = &[ControlDecl::new(
    "rate",
    DeclKind::Number { min: 0.0, max: 1.0 },
    RtValue::F32(0.5),
    "The count's height",
)];

static TABLE: ControlTable = ControlTable::of(DECLS);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Gate,
    Count,
    Times,
    Smooth,
    Plain,
}

pub(crate) struct Rester {
    kind: Kind,
    count: u64,
    rate: f32,
    smoothed: f32,
    cells: Arc<ControlCells>,
    inputs: [[f32; MAX_BLOCK]; 2],
    out: [f32; MAX_BLOCK],
}

pub(crate) struct ResterFactory;

impl ModuleFactory for ResterFactory {
    fn type_id(&self) -> &'static str {
        "rester"
    }

    fn config_keys(&self) -> &'static [crate::module_config::ConfigKey] {
        const {
            &[
                crate::module_config::ConfigKey::text("kind"),
                crate::module_config::ConfigKey::float("rate"),
            ]
        }
    }

    fn build(
        &self,
        _sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let kind = match config.get("kind").and_then(serde_json::Value::as_str) {
            Some("gate") => Kind::Gate,
            Some("count") => Kind::Count,
            Some("times") => Kind::Times,
            Some("smooth") => Kind::Smooth,
            _ => Kind::Plain,
        };
        let rate = config.get("rate").and_then(serde_json::Value::as_f64);
        let rate = rate.map_or(0.5, |rate| rate as f32);
        let cells = Arc::new(ControlCells::new([RtValue::F32(rate)]));
        let surface = DeclaredSurface::new(TABLE.clone(), cells.clone());
        let rester = Rester {
            kind,
            count: 0,
            rate,
            smoothed: 0.0,
            cells,
            inputs: [[0.0; MAX_BLOCK]; 2],
            out: [0.0; MAX_BLOCK],
        };
        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(rester)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(surface)),
            sink: None,
        })
    }
}

impl Module for Rester {
    fn name(&self) -> &str {
        "Rester"
    }

    fn process(&mut self, frames: usize) -> bool {
        for i in 0..frames {
            let input = self.inputs[0][i];
            self.out[i] = match self.kind {
                Kind::Gate | Kind::Plain => input,
                Kind::Times => input * self.inputs[1][i],
                Kind::Count => {
                    self.count += 1;
                    (self.count % 97) as f32 / 97.0 * self.rate
                }
                Kind::Smooth => {
                    self.smoothed += (input - self.smoothed) / 16.0;
                    self.smoothed
                }
            };
        }
        true
    }

    fn inputs(&self) -> &[&str] {
        match self.kind {
            Kind::Count => &[],
            Kind::Times => &["a", "b"],
            _ => &["in"],
        }
    }

    fn outputs(&self) -> &[&str] {
        &["out"]
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        &mut self.inputs[index.min(1)]
    }

    fn output_block(&self, _index: usize) -> &[f32] {
        &self.out
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        let index = self.input_port_index(port).ok_or("no such input")?;
        self.inputs[index].fill(value);
        Ok(())
    }

    fn get_output(&self, _port: &str) -> Result<f32, String> {
        Ok(self.out[0])
    }

    fn silent_while(&self, _output: usize) -> Option<Ports> {
        match self.kind {
            Kind::Gate => Some(0b1),
            Kind::Times => Some(0b10),
            // At rate 0 it counts zeros until a write moves the rate.
            Kind::Count if self.rate == 0.0 => Some(0),
            _ => None,
        }
    }

    fn skip(&self, _inputs: &dyn InputBounds) -> Skip {
        match self.kind {
            Kind::Gate | Kind::Times => Skip::Still(0),
            Kind::Count => Skip::Exact(0),
            Kind::Smooth => Skip::Settles(512),
            Kind::Plain => Skip::Never,
        }
    }

    fn advance(&mut self, frames: u64) {
        self.count += frames;
    }

    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        match (control, value) {
            (RATE, RtValue::F32(rate)) => {
                self.rate = rate.clamp(0.0, 1.0);
                Ok(RtValue::F32(self.rate))
            }
            _ => Err(Refusal::Unsupported),
        }
    }
}
