//! Curve: any signal mapped through a drawn line.
//!
//! The config lists `points`, `[x, y]` pairs, and the module joins them with
//! straight lines: the input is read along `x` and the output is the height
//! of the line there. Past the first and last point the output holds that
//! point's `y`. Two points make a scale and offset, or an inversion
//! (`[[-1, 1], [1, -1]]`); several make a velocity curve. It works on every
//! sample, so it also inverts audio.
//!
//! With `axis` set to `pitch` the input is a frequency in Hz and the `x`
//! values are note numbers (60 is middle C, 261.63 Hz), so the line is
//! straight against the keyboard, a semitone being one step along `x`. That
//! is key tracking: wire a pitch into `value` and a setting follows it.
//!
//! The points are config, not controls: a reload that changes them rebuilds
//! the module.
//!
//! ```json
//! { "id": "brighter_up_high", "type": "curve", "config": {
//!     "axis": "pitch", "points": [[36, 400], [96, 4000]] } }
//! ```

use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::module_config::{ConfigKey, ConfigReader, NumberRefusal};
use crate::{Module, MAX_BLOCK};

use self::line::{read_line, Line, POINTS_KEY};

mod line;
mod rest;
#[cfg(test)]
mod tests;

const TYPE_ID: &str = "curve";
const INPUTS: [&str; 1] = ["value"];
const OUTPUTS: [&str; 1] = ["value"];

const AXIS_KEY: ConfigKey = ConfigKey::text("axis");

/// A4, as a note number and in Hz: the anchor of equal temperament that
/// note numbers follow.
const A4_NOTE: f64 = 69.0;
const A4_HZ: f64 = 440.0;
/// Semitones in an octave.
const SEMITONES: f32 = 12.0;

/// What the input is read as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Axis {
    /// The input as it is.
    Linear,
    /// The input is a frequency in Hz, read as a note number.
    Pitch,
}

/// Factory for constructing [`Curve`] modules.
pub struct CurveFactory;

impl ModuleFactory for CurveFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const { &[POINTS_KEY, AXIS_KEY] }
    }

    fn build(
        &self,
        _sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let axis = match reader.get(AXIS_KEY.key) {
            None => Axis::Linear,
            Some(value) => match value.as_str() {
                Some("linear") => Axis::Linear,
                Some("pitch") => Axis::Pitch,
                _ => {
                    let expected = "linear or pitch".to_string();
                    let got = value.to_string();
                    return Err(reader
                        .refuse(AXIS_KEY.key, NumberRefusal { expected, got })
                        .into());
                }
            },
        };
        let curve = Curve::new(read_line(&reader)?, axis);
        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(curve)),
            handles: Vec::new(),
            control_surface: None,
            sink: None,
        })
    }
}

/// Maps its input through a line of points.
///
/// # Inputs
/// - `value`: the signal to map; a number that is not finite reads as below
///   the first point
///
/// # Outputs
/// - `value`: the line's height at the input
///
/// # Config
/// - `points`: 2 to 32 `[x, y]` pairs with `x` strictly rising (default
///   `[[0, 0], [1, 1]]`, the input unchanged)
/// - `axis`: `linear` (default) reads the input as it is; `pitch` reads it
///   as a frequency in Hz, and `x` as note numbers (an input at or below
///   0 Hz reads as below the first point)
pub struct Curve {
    line: Line,
    axis: Axis,
    /// `69 - 12 * log2(440)`: a frequency's note number is this plus
    /// `12 * log2(frequency)`.
    note_offset: f32,
    input: [f32; MAX_BLOCK],
    output: [f32; MAX_BLOCK],
}

impl Curve {
    fn new(line: Line, axis: Axis) -> Self {
        Self {
            line,
            axis,
            note_offset: (A4_NOTE - 12.0 * A4_HZ.log2()) as f32,
            input: [0.0; MAX_BLOCK],
            output: [0.0; MAX_BLOCK],
        }
    }

    /// The note number of `frequency`, or NaN (which the line reads as below
    /// its first point) for one that is not a positive, finite frequency.
    #[inline]
    fn note_number(&self, frequency: f32) -> f32 {
        if frequency >= f32::MIN_POSITIVE && frequency.is_finite() {
            self.note_offset + SEMITONES * crate::dsp::log2(frequency)
        } else {
            f32::NAN
        }
    }
}

impl Module for Curve {
    fn name(&self) -> &str {
        "Curve"
    }

    fn process(&mut self, frames: usize) -> bool {
        let frames = frames.min(MAX_BLOCK);
        match self.axis {
            Axis::Linear => {
                for (out, &x) in self.output[..frames].iter_mut().zip(&self.input[..frames]) {
                    *out = self.line.at(x);
                }
            }
            Axis::Pitch => {
                for index in 0..frames {
                    let x = self.note_number(self.input[index]);
                    self.output[index] = self.line.at(x);
                }
            }
        }
        true
    }

    fn skip(&self, _inputs: &dyn crate::InputBounds) -> crate::Skip {
        self.rest_skip()
    }

    fn silent_while(&self, _output: usize) -> Option<crate::Ports> {
        self.rest_silent_while()
    }

    fn inputs(&self) -> &[&str] {
        &INPUTS
    }

    fn outputs(&self) -> &[&str] {
        &OUTPUTS
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        &mut self.input
    }

    fn output_block(&self, _index: usize) -> &[f32] {
        &self.output
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        match port {
            "value" => {
                self.input.fill(value);
                Ok(())
            }
            _ => Err(format!("Unknown input port: {port}")),
        }
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        match port {
            "value" => Ok(self.output[0]),
            _ => Err(format!("Unknown output port: {port}")),
        }
    }
}
