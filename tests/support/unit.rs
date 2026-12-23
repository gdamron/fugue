//! A module built by name through the public registry and driven block by
//! block with named inputs, and input signals as functions of the frame.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use fugue::{GraphModule, Module, ModuleRegistry};
use serde_json::Value;

pub const SR: u32 = 48_000;

pub struct Unit {
    module: GraphModule,
    pub block: usize,
    pub t: usize,
}

/// An input: port name and its signal at absolute frame `t`.
pub type Input<'a> = (&'a str, &'a dyn Fn(usize) -> f32);

pub fn try_build(ty: &str, config: Value) -> Result<Unit, String> {
    try_build_at(ty, SR, config)
}

/// As [`try_build`], at another sample rate.
pub fn try_build_at(ty: &str, sample_rate: u32, config: Value) -> Result<Unit, String> {
    let built = ModuleRegistry::default()
        .build(ty, sample_rate, &config)
        .map_err(|err| err.to_string())?;
    Ok(Unit {
        module: built.module,
        block: 128,
        t: 0,
    })
}

pub fn build(ty: &str, config: Value) -> Unit {
    try_build(ty, config.clone()).unwrap_or_else(|err| panic!("{ty} builds with {config}: {err}"))
}

impl Unit {
    pub fn m(&self) -> &dyn Module {
        self.module.module()
    }

    pub fn set(&mut self, key: &str, value: f32) {
        (self.module.module_mut().set_control(key, value))
            .unwrap_or_else(|err| panic!("{key} accepts {value}: {err}"));
    }

    /// Renders `frames` frames; only the listed inputs are connected. Returns
    /// one vector per output port, in port order. `hook(t, unit)` runs before
    /// each block.
    pub fn run_with(
        &mut self,
        frames: usize,
        inputs: &[Input],
        hook: &mut dyn FnMut(usize, &mut Unit),
    ) -> Vec<Vec<f32>> {
        let ports: Vec<(usize, &dyn Fn(usize) -> f32)> = (inputs.iter())
            .map(|(name, sig)| {
                let idx = self.m().input_port_index(name);
                (idx.unwrap_or_else(|| panic!("has an input {name}")), *sig)
            })
            .collect();
        for &(idx, _) in &ports {
            self.module.module_mut().set_input_connected(idx, true);
        }
        let mut out = vec![Vec::with_capacity(frames); self.m().outputs().len()];
        let mut done = 0;
        while done < frames {
            let n = self.block.min(frames - done);
            hook(self.t, self);
            let (t, m) = (self.t, self.module.module_mut());
            for &(idx, sig) in &ports {
                for (k, x) in m.input_block_mut(idx)[..n].iter_mut().enumerate() {
                    *x = sig(t + k);
                }
            }
            assert!(m.process(n), "module stays active");
            for (o, buf) in out.iter_mut().enumerate() {
                buf.extend_from_slice(&m.output_block(o)[..n]);
            }
            self.t += n;
            done += n;
        }
        out
    }

    /// As [`Self::run_with`], each input a slice that starts at the frame the
    /// unit is on, for as many frames as the shortest has.
    pub fn run_slices(
        &mut self,
        inputs: &[(&str, &[f32])],
        hook: &mut dyn FnMut(usize, &mut Unit),
    ) -> Vec<Vec<f32>> {
        let start = self.t;
        let frames = inputs.iter().map(|(_, x)| x.len()).min().unwrap();
        let signals: Vec<_> = (inputs.iter())
            .map(|&(name, x)| (name, move |t: usize| x[t - start]))
            .collect();
        let inputs: Vec<Input> = (signals.iter())
            .map(|(name, signal)| (*name, signal as &dyn Fn(usize) -> f32))
            .collect();
        self.run_with(frames, &inputs, hook)
    }

    /// The position of the output called `name` in what a run returns.
    pub fn output(&self, name: &str) -> usize {
        (self.m().output_port_index(name))
            .unwrap_or_else(|| panic!("has an output {name}, has {:?}", self.m().outputs()))
    }

    pub fn run(&mut self, frames: usize, inputs: &[Input]) -> Vec<Vec<f32>> {
        self.run_with(frames, inputs, &mut |_, _| {})
    }
}

pub fn secs(s: f64) -> usize {
    (s * f64::from(SR)).round() as usize
}

pub fn db_to_amp(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub fn sine(amp: f64, freq: f64) -> impl Fn(usize) -> f32 {
    move |t| (amp * (std::f64::consts::TAU * freq * t as f64 / f64::from(SR)).sin()) as f32
}

/// Deterministic white noise in [-amp, amp), the same for the same `t`.
pub fn noise(amp: f32, seed: u32) -> impl Fn(usize) -> f32 {
    move |t| {
        let mut s = (t as u32).wrapping_mul(2_654_435_761) ^ seed;
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        ((s >> 8) as f32 / (1 << 23) as f32 - 1.0) * amp
    }
}
