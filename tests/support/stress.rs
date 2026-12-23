//! Random writes to every control and random inputs, with every output
//! sample checked.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use std::fmt::Display;

use fugue::dsp::Rng;
use fugue::{ControlKind, ControlMeta};

/// A module that [`Stress`] can drive.
pub trait Stressed {
    fn controls(&self) -> Vec<ControlMeta>;
    fn set(&mut self, key: &str, value: f32);
    /// The samples of input `port` for the next `process`.
    fn input(&mut self, port: usize) -> &mut [f32];
    fn process(&mut self, frames: usize);
    /// The first `frames` samples of each output, by name.
    fn outputs(&self, frames: usize) -> Vec<(&'static str, &[f32])>;
}

/// What an input is given.
#[derive(Clone, Copy, Debug)]
pub enum Input {
    /// A frequency, log-uniform from 20 Hz to 20 kHz.
    Audible,
    /// A value in the range.
    Between(f32, f32),
    /// Pulses of up to 64 frames at random times, so edges land anywhere.
    Pulses,
    /// 480 Hz pulses at 48 kHz: 10 frames high every 100.
    Train,
    /// High throughout.
    High,
}

pub struct Stress<'a> {
    pub seed: u64,
    pub frames: usize,
    /// Controls left as they are.
    pub kept: &'a [&'a str],
    /// Controls drawn from this range and not from their own.
    pub pinned: &'a [(&'a str, f32, f32)],
    pub inputs: &'a [(usize, Input)],
}

/// Frames per `process` call, whether [`Input::Audible`] and
/// [`Input::Between`] change every sample or every call, and the share of the
/// frames played this way.
const MODES: [(usize, bool, f64); 3] = [(1024, false, 0.4), (32, true, 0.4), (1, true, 0.2)];

impl Stress<'_> {
    /// Drives `rig` through [`MODES`], every control written before every
    /// call, and checks its outputs with [`assert_bounded`].
    pub fn run(&self, rig: &mut impl Stressed, context: impl Display) {
        let mut rng = Rng::new(self.seed);
        let (mut high_left, mut frame) = (0, 0);
        for (block, per_sample, share) in MODES {
            for _ in 0..(self.frames as f64 * share) as usize / block {
                self.write_controls(rig, &mut rng);
                let mut values: Vec<f32> = (self.inputs.iter())
                    .map(|(_, input)| draw(*input, &mut rng))
                    .collect();
                for i in 0..block {
                    for ((port, input), value) in self.inputs.iter().zip(&mut values) {
                        *value = match input {
                            Input::Pulses => pulse(&mut high_left, &mut rng),
                            Input::Train => f32::from((frame + i) % 100 < 10),
                            Input::High => 1.0,
                            _ if per_sample => draw(*input, &mut rng),
                            _ => *value,
                        };
                        rig.input(*port)[i] = *value;
                    }
                }
                rig.process(block);
                for (name, x) in rig.outputs(block) {
                    let at = format_args!("{context}, {block}-frame calls, from frame {frame}");
                    assert_bounded(x, name, at);
                }
                frame += block;
            }
        }
    }

    fn write_controls(&self, rig: &mut impl Stressed, rng: &mut Rng) {
        for meta in rig.controls() {
            if self.kept.contains(&meta.key.as_str()) {
                continue;
            }
            let pinned = self.pinned.iter().find(|(key, ..)| *key == meta.key);
            let value = match (&meta.kind, pinned) {
                (_, Some((_, lo, hi))) => between(rng, *lo, *hi),
                (ControlKind::Number { min, max, .. }, _) => between(rng, *min, *max),
                (ControlKind::Bool, _) => (rng.next_u32() & 1) as f32,
                (ControlKind::String { options: Some(o) }, _) => {
                    (rng.next_u32() as usize % o.len()) as f32
                }
                (ControlKind::String { options: None }, _) => continue,
            };
            rig.set(&meta.key, value);
        }
    }
}

fn between(rng: &mut Rng, lo: f32, hi: f32) -> f32 {
    lo + rng.unit() * (hi - lo)
}

/// The next value of an input that is not a gate; a gate draws nothing.
fn draw(input: Input, rng: &mut Rng) -> f32 {
    match input {
        Input::Audible => 20.0 * 1000f32.powf(rng.unit()),
        Input::Between(lo, hi) => between(rng, lo, hi),
        Input::Pulses | Input::Train | Input::High => 0.0,
    }
}

fn pulse(high_left: &mut u32, rng: &mut Rng) -> f32 {
    if *high_left > 0 {
        *high_left -= 1;
        1.0
    } else if rng.unit() < 0.003 {
        *high_left = rng.next_u32() % 64;
        1.0
    } else {
        0.0
    }
}

/// Every sample of `x` is finite, within [-1, 1] and not subnormal:
/// subnormal samples slow the audio thread down on some processors.
pub fn assert_bounded(x: &[f32], what: &str, context: impl Display) {
    for (i, v) in x.iter().enumerate() {
        assert!(
            *v == 0.0 || v.is_normal(),
            "{what} non-finite or subnormal ({v:e}) in {context}, sample {i}"
        );
        assert!(
            v.abs() <= 1.0,
            "{what} out of range ({v}) in {context}, sample {i}"
        );
    }
}
