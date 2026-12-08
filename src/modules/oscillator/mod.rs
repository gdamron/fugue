//! Oscillator module for waveform generation.

use std::sync::Arc;

use crate::control_request::{
    apply_declared, local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable,
    Refusal, RtValue,
};
use crate::dsp::{Phase, PhaseStep};
use crate::factory::{apply_control_keys, GraphModule, ModuleBuildResult, ModuleFactory};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{ConfigKey, ConfigReader};
use crate::traits::ControlMeta;
use crate::Module;
use std::f32::consts::PI;

use self::controls::{AMPLITUDE_MOD_DEPTH, FREQUENCY, FREQUENCY_MOD_DEPTH, TABLE, WAVEFORM};
pub(crate) use self::controls::{WAVEFORMS, WAVEFORM_SPELLINGS};
pub use self::waveform::OscillatorType;

mod controls;
mod inputs;
mod outputs;
mod rest;
mod waveform;

/// Sine approximation over the full cycle via a shaped parabolic fit.
///
/// Input `phase` is in [0, 1). Max error is about 0.12% while preserving the
/// sine zero crossings and extrema.
#[inline(always)]
fn fast_sine(phase: f32) -> f32 {
    let x = phase * 2.0 * PI;
    let x = if x > PI { x - 2.0 * PI } else { x };

    let y = (4.0 / PI) * x + (-4.0 / (PI * PI)) * x * x.abs();
    0.225 * (y * y.abs() - y) + y
}

/// Factory for constructing Oscillator modules from configuration.
pub struct OscillatorFactory;

const TYPE_ID: &str = "oscillator";
const FREQUENCY_KEY: ConfigKey = ConfigKey::float("frequency");
const FREQUENCY_MOD_DEPTH_KEY: ConfigKey = ConfigKey::float("frequency_mod_depth");
const AMPLITUDE_MOD_DEPTH_KEY: ConfigKey = ConfigKey::float("amplitude_mod_depth");

impl ModuleFactory for OscillatorFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn labels(&self) -> crate::TypeLabels {
        crate::TypeLabels {
            module: None,
            inputs: &[("frequency_mod", "FM"), ("amplitude_mod", "AM")],
            outputs: &[],
        }
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        &[
            FREQUENCY_KEY,
            FREQUENCY_MOD_DEPTH_KEY,
            AMPLITUDE_MOD_DEPTH_KEY,
        ]
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let frequency = reader.float(&FREQUENCY_KEY)?.unwrap_or(440.0);
        let fm_amount = reader.float(&FREQUENCY_MOD_DEPTH_KEY)?.unwrap_or(0.0);
        let am_amount = reader.float(&AMPLITUDE_MOD_DEPTH_KEY)?.unwrap_or(0.0);
        let initial = [frequency, fm_amount, am_amount];
        built(sample_rate, initial, config, |key| key == "waveform")
    }
}

/// An oscillator and its surface, starting from `frequency`, `fm_amount`
/// and `am_amount`, with `config`'s control keys that `applied` names
/// written over them (by name, as a client would).
pub(crate) fn built(
    sample_rate: u32,
    [frequency, fm_amount, am_amount]: [f32; 3],
    config: &serde_json::Value,
    applied: impl Fn(&str) -> bool,
) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
    let cells = Arc::new(ControlCells::new(controls::defaults()));
    cells.publish(FREQUENCY, RtValue::F32(frequency));
    cells.publish(FREQUENCY_MOD_DEPTH, RtValue::F32(fm_amount));
    cells.publish(AMPLITUDE_MOD_DEPTH, RtValue::F32(am_amount));
    let surface = DeclaredSurface::new(TABLE.clone(), cells.clone());
    apply_control_keys(&surface, config, applied)?;
    let osc = Oscillator::with_cells(sample_rate, cells);
    Ok(ModuleBuildResult {
        module: GraphModule::Module(Box::new(osc)),
        handles: Vec::new(),
        control_surface: Some(Arc::new(surface)),
        sink: None,
    })
}

/// A waveform generator that produces audio signals.
///
/// # Inputs
/// - `frequency`: Frequency in Hz (overrides control if connected)
/// - `frequency_mod`: Frequency modulation signal (scaled by frequency_mod_depth)
/// - `amplitude_mod`: Amplitude modulation signal (scaled by amplitude_mod_depth)
///
/// # Outputs
/// - `audio`: Generated audio waveform
///
/// # Controls
/// - `frequency`: Base frequency in Hz (default: 440.0)
/// - `waveform`: Waveform (0=Sine, 1=Square, 2=Sawtooth, 3=Triangle)
/// - `frequency_mod_depth`: Frequency modulation depth in Hz (default: 0.0)
/// - `amplitude_mod_depth`: Amplitude modulation depth 0.0-1.0 (default: 0.0)
pub struct Oscillator {
    /// Where the oscillator is in its cycle, kept exact however long it
    /// runs (an `f32` accumulator drifts about 72 samples in ten minutes at
    /// 220 Hz).
    exact: Phase,
    /// `exact` as the `f32` the waveforms read, in `[0, 1)`.
    phase: f32,
    /// One sample's length in seconds, for the phase step.
    sample_period: f64,
    /// The last frame the last block played, whose pitch a rest holds.
    last_frame: usize,

    // Controls, applied on the thread running the oscillator.
    frequency: f32,
    waveform: OscillatorType,
    fm_amount: f32,
    am_amount: f32,
    cells: Arc<ControlCells>,

    // Signal inputs
    inputs: inputs::OscillatorInputs,

    // Cached output
    outputs: outputs::OscillatorOutputs,
}

impl Oscillator {
    /// Creates a new oscillator at 440 Hz with no modulation.
    pub fn new(sample_rate: u32, osc_type: OscillatorType) -> Self {
        let mut osc = Self::with_cells(
            sample_rate,
            Arc::new(ControlCells::new(controls::defaults())),
        );
        osc.set_type(osc_type);
        osc
    }

    /// An oscillator holding what `cells` hold, applied (so clamped).
    fn with_cells(sample_rate: u32, cells: Arc<ControlCells>) -> Self {
        let mut osc = Self {
            exact: Phase::ZERO,
            phase: 0.0,
            sample_period: 1.0 / f64::from(sample_rate.max(1)),
            last_frame: 0,
            frequency: 440.0,
            waveform: OscillatorType::Sine,
            fm_amount: 0.0,
            am_amount: 0.0,
            cells,
            inputs: inputs::OscillatorInputs::new(),
            outputs: outputs::OscillatorOutputs::new(),
        };
        for index in 0..TABLE.len() {
            let index = ControlIndex(index as u16);
            if let Some(value) = osc.cells.load(index) {
                let _ = apply_declared(&mut osc, index, value);
            }
        }
        osc
    }

    /// Returns the effective frequency (signal or control) at frame 0.
    #[cfg(test)]
    fn effective_frequency(&self) -> f32 {
        self.inputs.frequency(0, self.frequency)
    }

    /// Sets the oscillator frequency in Hz (legacy API).
    pub fn with_frequency(mut self, freq: f32) -> Self {
        self.set_frequency(freq);
        self
    }

    /// Sets the frequency modulation depth in Hz (legacy API).
    pub fn with_fm_amount(mut self, amount: f32) -> Self {
        self.set_fm_amount(amount);
        self
    }

    /// Sets the amplitude modulation depth (legacy API).
    pub fn with_am_amount(mut self, amount: f32) -> Self {
        self.set_am_amount(amount);
        self
    }

    /// Sets the oscillator frequency in Hz (legacy API).
    pub fn set_frequency(&mut self, freq: f32) {
        let _ = apply_declared(self, FREQUENCY, RtValue::F32(freq));
    }

    /// Changes the waveform type (legacy API).
    pub fn set_type(&mut self, osc_type: OscillatorType) {
        let _ = apply_declared(self, WAVEFORM, RtValue::U32(osc_type.position()));
    }

    /// Sets the frequency modulation depth in Hz (legacy API).
    pub fn set_fm_amount(&mut self, amount: f32) {
        let _ = apply_declared(self, FREQUENCY_MOD_DEPTH, RtValue::F32(amount));
    }

    /// Sets the amplitude modulation depth (legacy API).
    pub fn set_am_amount(&mut self, amount: f32) {
        let _ = apply_declared(self, AMPLITUDE_MOD_DEPTH, RtValue::F32(amount));
    }

    /// The step `frequency` Hz takes each sample.
    #[inline(always)]
    fn step(&self, frequency: f32) -> PhaseStep {
        PhaseStep::from_cycles(f64::from(frequency) * self.sample_period)
    }

    /// The step every frame of this block takes, when nothing modulates
    /// the frequency: the control's, with no frequency signal and no FM.
    #[inline]
    fn steady_step(&self, control_frequency: f32, fm_amount: f32) -> Option<PhaseStep> {
        (!self.inputs.frequency_connected() && fm_amount == 0.0)
            .then(|| self.step(control_frequency))
    }

    /// Generates frame `i` from scalar controls sampled for this process call
    /// and modulation inputs that remain audio-rate, stepping by `steady`
    /// when the block's step is known ahead.
    #[inline(always)]
    fn generate_sample_with(
        &mut self,
        i: usize,
        control_frequency: f32,
        fm_amount: f32,
        am_amount: f32,
        osc_type: OscillatorType,
        steady: Option<PhaseStep>,
    ) -> f32 {
        let sample = match osc_type {
            OscillatorType::Sine => fast_sine(self.phase),
            OscillatorType::Square => {
                if self.phase < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            OscillatorType::Sawtooth => 2.0 * self.phase - 1.0,
            OscillatorType::Triangle => 4.0 * (self.phase - 0.5).abs() - 1.0,
        };

        let step = steady.unwrap_or_else(|| {
            let base_freq = self.inputs.frequency(i, control_frequency);
            self.step(base_freq + self.inputs.fm(i) * fm_amount)
        });
        // Through-zero FM makes the step negative, and the phase wraps
        // backwards; a step past a cycle keeps its fraction.
        self.exact.advance(step);
        self.phase = self.exact.to_f32();

        let amp_scale = if am_amount > 0.0 {
            let normalized_amp = (self.inputs.am(i) + 1.0) * 0.5;
            1.0 - am_amount + (normalized_amp * am_amount)
        } else {
            1.0
        };

        sample * amp_scale
    }

    /// Generates the sample for frame `i`, reading per-sample modulation inputs.
    pub(crate) fn generate_sample(&mut self, i: usize) -> f32 {
        let control_frequency = if self.inputs.frequency_connected() {
            0.0
        } else {
            self.frequency
        };
        self.generate_sample_with(
            i,
            control_frequency,
            self.fm_amount,
            self.am_amount,
            self.waveform,
            None,
        )
    }

    /// Resets the oscillator phase to zero.
    pub fn reset(&mut self) {
        self.exact = Phase::ZERO;
        self.phase = 0.0;
    }

    /// Generates the next sample (legacy API).
    pub fn next_sample(&mut self) -> f32 {
        self.generate_sample(0)
    }
}

impl Module for Oscillator {
    fn name(&self) -> &str {
        "Oscillator"
    }

    fn process(&mut self, frames: usize) -> bool {
        // Scalar controls are block-rate. Signal/FM/AM inputs remain
        // audio-rate, and feedback groups call process(1).
        let control_frequency = if self.inputs.frequency_connected() {
            0.0
        } else {
            self.frequency
        };
        let fm_amount = self.fm_amount;
        let am_amount = self.am_amount;
        let osc_type = self.waveform;
        let steady = self.steady_step(control_frequency, fm_amount);

        let mut i = 0;
        while i < frames {
            let audio = self.generate_sample_with(
                i,
                control_frequency,
                fm_amount,
                am_amount,
                osc_type,
                steady,
            );
            self.outputs.set(i, audio);
            i += 1;
        }
        if frames > 0 {
            self.last_frame = frames - 1;
        }
        true
    }

    fn skip(&self, _inputs: &dyn crate::InputBounds) -> crate::Skip {
        self.rest_skip()
    }

    fn advance(&mut self, frames: u64) {
        self.rest_advance(frames);
    }

    fn inputs(&self) -> &[&str] {
        &inputs::INPUTS
    }

    fn outputs(&self) -> &[&str] {
        &outputs::OUTPUTS
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        self.inputs.block_mut(index)
    }

    fn output_block(&self, index: usize) -> &[f32] {
        self.outputs.block(index)
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        self.inputs.set(port, value)
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(port)
    }

    fn set_input_connected(&mut self, index: usize, connected: bool) {
        self.inputs.set_connected(index, connected);
    }

    fn input_rest(&self, index: usize) -> Option<f32> {
        // An unpatched `frequency` gives way to the control.
        Some(if index == 0 { self.frequency } else { 0.0 })
    }

    fn input_fades_in(&self, index: usize) -> bool {
        // A sounding modulator patched into `amplitude_mod` would step the
        // level, so it ramps in from rest at 0, as an audio input does. FM
        // bends the pitch without a step in the wave, and a pitch takes at
        // once.
        index == 2
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        let applied = match (control, value) {
            (FREQUENCY, RtValue::F32(frequency)) => {
                self.frequency = frequency.max(0.0);
                RtValue::F32(self.frequency)
            }
            (WAVEFORM, RtValue::U32(position)) => {
                self.waveform = OscillatorType::from_position(position).ok_or(Refusal::Invalid)?;
                value
            }
            (FREQUENCY_MOD_DEPTH, RtValue::F32(amount)) => {
                self.fm_amount = amount;
                value
            }
            (AMPLITUDE_MOD_DEPTH, RtValue::F32(amount)) => {
                self.am_amount = amount.clamp(0.0, 1.0);
                RtValue::F32(self.am_amount)
            }
            _ => return Err(Refusal::Unsupported),
        };
        Ok(applied)
    }

    fn controls(&self) -> Vec<ControlMeta> {
        local_controls(self)
    }

    fn get_control(&self, key: &str) -> Result<f32, String> {
        local_get(self, key)
    }

    fn set_control(&mut self, key: &str, value: f32) -> Result<(), String> {
        local_set(self, key, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_BLOCK;

    #[test]
    fn test_fast_sine_cardinal_points() {
        let epsilon = 0.000_001;

        assert!(fast_sine(0.0).abs() < epsilon);
        assert!((fast_sine(0.25) - 1.0).abs() < epsilon);
        assert!(fast_sine(0.5).abs() < epsilon);
        assert!((fast_sine(0.75) + 1.0).abs() < epsilon);
    }

    #[test]
    fn test_fast_sine_matches_reference_with_bounded_error() {
        let max_error = (0..1024)
            .map(|i| {
                let phase = i as f32 / 1024.0;
                (fast_sine(phase) - (phase * 2.0 * PI).sin()).abs()
            })
            .fold(0.0, f32::max);

        assert!(
            max_error < 0.001_3,
            "max sine approximation error {max_error}"
        );
    }

    #[test]
    fn test_fast_sine_has_no_half_cycle_discontinuity() {
        let before = fast_sine(0.5 - 0.000_1);
        let at = fast_sine(0.5);
        let after = fast_sine(0.5 + 0.000_1);

        assert!(before.abs() < 0.001);
        assert!(at.abs() < 0.000_001);
        assert!(after.abs() < 0.001);
    }

    #[test]
    fn test_oscillator_signal_overrides_control() {
        let mut osc = Oscillator::new(44100, OscillatorType::Sine);

        // Set control frequency
        osc.set_control("frequency", 440.0).unwrap();

        // Signal input should override
        osc.set_input("frequency", 880.0).unwrap();
        assert_eq!(osc.effective_frequency(), 880.0);

        // After disconnecting the frequency port, should use control again
        osc.set_input_connected(0, false);
        assert_eq!(osc.effective_frequency(), 440.0);
    }

    #[test]
    fn through_zero_fm_keeps_every_waveform_in_range() {
        let sample_rate = 48_000;
        for osc_type in [
            OscillatorType::Sine,
            OscillatorType::Square,
            OscillatorType::Sawtooth,
            OscillatorType::Triangle,
        ] {
            // 1 kHz of FM depth around 220 Hz swings the frequency from
            // -780 Hz to 1220 Hz, through zero twice per modulator cycle.
            let mut osc = Oscillator::new(sample_rate, osc_type)
                .with_frequency(220.0)
                .with_fm_amount(1_000.0);
            let mut modulator_phase = 0.0f32;
            for block in 0..200 {
                let fm = osc.input_block_mut(1);
                for value in fm.iter_mut() {
                    *value = (modulator_phase * 2.0 * PI).sin();
                    modulator_phase = (modulator_phase + 3.0 / sample_rate as f32).fract();
                }
                osc.process(MAX_BLOCK);
                for (i, &sample) in osc.output_block(0)[..MAX_BLOCK].iter().enumerate() {
                    // `fast_sine` rounds a hair past its peak (1.0000001).
                    assert!(
                        sample.abs() <= 1.0 + 1e-6,
                        "{osc_type:?} block {block} frame {i}: {sample}"
                    );
                }
                assert!((0.0..=1.0).contains(&osc.phase), "phase {}", osc.phase);
            }
        }
    }

    #[test]
    fn negative_frequency_runs_the_saw_backwards_in_range() {
        let sample_rate = 48_000;
        let mut osc = Oscillator::new(sample_rate, OscillatorType::Sawtooth)
            .with_frequency(0.0)
            .with_fm_amount(sample_rate as f32 / 8.0);
        osc.input_block_mut(1)[..4].fill(-1.0);

        osc.process(4);

        // Each step moves the phase back an eighth of a cycle from 0.
        assert_eq!(&osc.output_block(0)[..4], &[-1.0, 0.75, 0.5, 0.25]);
    }

    /// A steady saw keeps exact time: after a minute its phase is within
    /// 1e-9 cycles of the frequency times the time (an `f32` accumulator
    /// was about 0.03 cycles off).
    #[test]
    fn a_steady_oscillator_keeps_exact_time() {
        let sample_rate = 48_000;
        let mut osc = Oscillator::new(sample_rate, OscillatorType::Sawtooth).with_frequency(220.0);
        let blocks = 60 * sample_rate as usize / MAX_BLOCK;
        for _ in 0..blocks {
            osc.process(MAX_BLOCK);
        }
        let frames = blocks * MAX_BLOCK;
        let exact = (220.0 * frames as f64 / f64::from(sample_rate)).fract();
        let off = (osc.exact.cycles() - exact).abs();
        assert!(off.min(1.0 - off) < 1e-9, "{off} cycles off");
    }

    /// A frequency signal and FM step the phase sample by sample; at a
    /// steady value they land exactly where the control's block step
    /// does.
    #[test]
    fn a_signal_steps_the_phase_as_the_control_does() {
        let sample_rate = 48_000;
        let mut by_control =
            Oscillator::new(sample_rate, OscillatorType::Sawtooth).with_frequency(330.0);
        let mut by_signal = Oscillator::new(sample_rate, OscillatorType::Sawtooth);
        by_signal.set_input_connected(0, true);
        let mut by_fm = Oscillator::new(sample_rate, OscillatorType::Sawtooth)
            .with_frequency(0.0)
            .with_fm_amount(330.0);
        for _ in 0..100 {
            by_signal.input_block_mut(0).fill(330.0);
            by_fm.input_block_mut(1).fill(1.0);
            for osc in [&mut by_control, &mut by_signal, &mut by_fm] {
                osc.process(MAX_BLOCK);
            }
        }
        assert_eq!(by_signal.exact, by_control.exact);
        assert_eq!(by_fm.exact, by_control.exact);
    }

    /// A non-finite frequency for a sample holds the phase rather than
    /// losing it: the oscillator carries on once the signal is sane.
    #[test]
    fn a_non_finite_frequency_holds_the_phase() {
        let mut osc = Oscillator::new(48_000, OscillatorType::Sawtooth);
        osc.set_input_connected(0, true);
        let frequency = osc.input_block_mut(0);
        frequency[..4].copy_from_slice(&[12_000.0, f32::NAN, f32::INFINITY, 12_000.0]);
        osc.process(4);
        assert_eq!(&osc.output_block(0)[..4], &[-1.0, -0.5, -0.5, -0.5]);
        assert_eq!(osc.phase, 0.5);
    }

    #[test]
    fn test_connected_frequency_remains_audio_rate() {
        let sample_rate = 44_100;
        let mut osc = Oscillator::new(sample_rate, OscillatorType::Sawtooth);
        let frequency = osc.input_block_mut(0);
        frequency[..3].copy_from_slice(&[0.0, sample_rate as f32 / 4.0, 0.0]);
        osc.set_input_connected(0, true);

        osc.process(3);

        assert_eq!(&osc.output_block(0)[..3], &[-1.0, -1.0, -0.5]);
    }
}
