//! One rig over both ways of rendering a document, offline and live, so a
//! test can hold them to the same behavior. A suite adds what only it needs
//! in an `impl Rig` of its own.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use fugue::{ControlValue, Invention, RenderEngine, RunningInvention};
use serde_json::Value;

#[path = "pump.rs"]
mod pump;

use pump::Pump;
pub use pump::{BLOCK, RATE};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Offline,
    Live,
}

pub const MODES: [Mode; 2] = [Mode::Offline, Mode::Live];

/// A document rendered by the offline engine, or playing live with its audio
/// callback called by hand.
pub enum Rig {
    Offline(RenderEngine),
    Live(RunningInvention, Pump),
}

/// `doc` as an invention.
pub fn parse(doc: &Value) -> Invention {
    serde_json::from_value(doc.clone()).unwrap_or_else(|e| panic!("parses: {e}\n{doc:#}"))
}

impl Rig {
    pub fn start(mode: Mode, doc: &Value) -> Rig {
        match mode {
            Mode::Offline => {
                let mut engine = RenderEngine::new(RATE);
                engine
                    .load_json(&doc.to_string())
                    .unwrap_or_else(|e| panic!("loads offline: {e}\n{doc:#}"));
                engine.set_block_size(BLOCK);
                Rig::Offline(engine)
            }
            Mode::Live => {
                let (running, pump) = pump::play(parse(doc));
                Rig::Live(running, pump)
            }
        }
    }

    /// The left channel of `frames` frames (whole blocks).
    pub fn render(&mut self, frames: usize) -> Vec<f32> {
        assert_eq!(frames % BLOCK, 0, "render whole blocks");
        match self {
            Rig::Offline(engine) => {
                let mut buffer = vec![0.0f32; frames * 2];
                engine.render_interleaved(&mut buffer).expect("renders");
                buffer.into_iter().step_by(2).collect()
            }
            Rig::Live(_, pump) => pump.left(frames / BLOCK),
        }
    }

    /// Writes a number, as performed, to a control.
    pub fn set(&self, module: &str, key: &str, value: f32) {
        let value = ControlValue::Number(value);
        match self {
            Rig::Offline(engine) => engine.set_control(module, key, value).expect("sets"),
            Rig::Live(running, _) => running.set_control(module, key, value).expect("sets"),
        }
    }

    /// The number a control reads now.
    pub fn get(&self, module: &str, key: &str) -> f32 {
        let value = match self {
            Rig::Offline(engine) => engine.get_control(module, key).expect("gets"),
            Rig::Live(running, _) => {
                running.announce_applied();
                running.get_control(module, key).expect("gets")
            }
        };
        value.as_number().expect("a number")
    }

    /// Patches a cable, to land at the next block.
    pub fn connect(&mut self, from: &str, from_port: &str, to: &str, to_port: &str) {
        match self {
            Rig::Offline(engine) => engine.connect(from, from_port, to, to_port),
            Rig::Live(running, _) => running.connect(from, from_port, to, to_port),
        }
        .expect("connects");
    }

    /// Unpatches a cable, to land at the next block.
    pub fn disconnect(&mut self, from: &str, from_port: &str, to: &str, to_port: &str) {
        match self {
            Rig::Offline(engine) => engine.disconnect(from, from_port, to, to_port),
            Rig::Live(running, _) => running.disconnect(from, from_port, to, to_port),
        }
        .expect("disconnects");
    }

    /// The running invention of a live rig.
    pub fn running(&mut self) -> &mut RunningInvention {
        match self {
            Rig::Live(running, _) => running,
            Rig::Offline(_) => panic!("live only"),
        }
    }
}
