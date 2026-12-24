//! Ported from Mutable Instruments' `plaits/dsp/oscillator/variable_shape_oscillator.h`
//! (MIT, Copyright 2016 Emilie Gillet), adapted to Fugue's block processing.
//! See THIRD_PARTY_NOTICES.md.
//!
//! A continuously variable waveform, triangle through saw to square, with
//! pulse width and optional hard sync to a master oscillator. Every
//! discontinuity, in value or in slope, is smoothed with a polyBLEP.

use crate::dsp::{BlockRamp, Phase};
use crate::modules::macro_oscillator::engine::{
    next_blep_sample, next_integrated_blep_sample, this_blep_sample, this_integrated_blep_sample,
    EngineBlock, MAX_FREQUENCY,
};
use crate::modules::macro_oscillator::frequency_ramp::FrequencyRamp;

pub(in crate::modules::macro_oscillator) struct VariableShapeOscillator {
    /// The phases, kept exact however long they run: the master's cycle
    /// resets the slave when synced.
    master_phase: Phase,
    slave_phase: Phase,
    next_sample: f32,
    previous_pw: f32,
    high: bool,

    master_frequency: FrequencyRamp,
    slave_frequency: FrequencyRamp,
    pw: BlockRamp,
    waveshape: BlockRamp,
}

impl VariableShapeOscillator {
    pub fn new() -> Self {
        Self {
            master_phase: Phase::ZERO,
            slave_phase: Phase::ZERO,
            next_sample: 0.0,
            previous_pw: 0.5,
            high: false,
            master_frequency: FrequencyRamp::new(0.0),
            slave_frequency: FrequencyRamp::new(0.01),
            pw: BlockRamp::new(0.5),
            waveshape: BlockRamp::new(0.0),
        }
    }

    /// Starts the master oscillator at `phase`, so two synced oscillators
    /// built together don't reset in step.
    pub fn with_master_phase(mut self, phase: f32) -> Self {
        self.master_phase = Phase::from_cycles(f64::from(phase));
        self
    }

    /// Renders `out.len()` samples at `frequency` (cycles per sample).
    /// `waveshape` runs triangle (0), saw (0.5) to square (1). With
    /// `sync`, a master oscillator at `master_frequency` resets the phase.
    /// Runs once a block; inlined, so a constant `sync` drops its tests
    /// from the sample loop.
    #[inline]
    pub fn render(
        &mut self,
        sync: bool,
        master_frequency: f64,
        frequency: f64,
        pw: f32,
        waveshape: f32,
        out: &mut EngineBlock,
    ) {
        let size = out.len();
        let master_frequency = master_frequency.min(f64::from(MAX_FREQUENCY));
        let cycles = frequency.min(f64::from(MAX_FREQUENCY));
        let frequency = cycles as f32;
        let pw = if frequency >= 0.25 {
            0.5
        } else {
            pw.clamp(frequency * 2.0, 1.0 - 2.0 * frequency)
        };

        let master_fm = self.master_frequency.steps(master_frequency, size);
        let fm = self.slave_frequency.steps(cycles, size);
        let mut pwm = self.pw.steps(pw, size);
        let mut waveshape_modulation = self.waveshape.steps(waveshape, size);

        let mut next_sample = self.next_sample;
        for (sample, (master, slave)) in out.iter_mut().zip(master_fm.zip(fm)) {
            let mut reset = false;
            let mut transition_during_reset = false;
            // How far into the sample the master's cycle ended, worked out
            // from the exact phase.
            let mut reset_at = 0.0f64;

            let mut this_sample = next_sample;
            next_sample = 0.0;

            let slave_frequency = slave.f32();
            let pw = pwm.next().unwrap_or(pw);
            let waveshape = waveshape_modulation.next().unwrap_or(waveshape);

            let square_amount = (waveshape - 0.5).max(0.0) * 2.0;
            let triangle_amount = (1.0 - waveshape * 2.0).max(0.0);
            let slope_up = 1.0 / pw;
            let slope_down = 1.0 / (1.0 - pw);

            if sync && self.master_phase.advance_past_end(master.step) {
                reset_at = self.master_phase.cycles() / master.cycles;
                let reset_time = reset_at as f32;
                let mut slave_phase_at_reset =
                    self.slave_phase.to_f32() + (1.0 - reset_time) * slave_frequency;
                reset = true;
                if slave_phase_at_reset >= 1.0 {
                    slave_phase_at_reset -= 1.0;
                    transition_during_reset = true;
                }
                if !self.high && slave_phase_at_reset >= pw {
                    transition_during_reset = true;
                }
                let value = naive_sample(
                    slave_phase_at_reset,
                    pw,
                    slope_up,
                    slope_down,
                    triangle_amount,
                    square_amount,
                );
                this_sample -= value * this_blep_sample(reset_time);
                next_sample -= value * next_blep_sample(reset_time);
            }

            // Whether the slave has passed the end of its cycle and not yet
            // wrapped: its reading is then past 1.
            let mut lap = self.slave_phase.advance_past_end(slave.step);
            // Each edge crossed this sample, until the phase rests short
            // of the next one.
            if transition_during_reset || !reset {
                loop {
                    if !self.high {
                        let phase = self.slave_phase.to_f32() + if lap { 1.0 } else { 0.0 };
                        if phase < pw {
                            break;
                        }
                        let t = (phase - pw) / (self.previous_pw - pw + slave_frequency);
                        let triangle_step =
                            (slope_up + slope_down) * slave_frequency * triangle_amount;
                        this_sample += square_amount * this_blep_sample(t);
                        next_sample += square_amount * next_blep_sample(t);
                        this_sample -= triangle_step * this_integrated_blep_sample(t);
                        next_sample -= triangle_step * next_integrated_blep_sample(t);
                        self.high = true;
                    }
                    if self.high {
                        if !lap {
                            break;
                        }
                        lap = false;
                        let t = (self.slave_phase.cycles() / slave.cycles) as f32;
                        let triangle_step =
                            (slope_up + slope_down) * slave_frequency * triangle_amount;
                        this_sample -= (1.0 - triangle_amount) * this_blep_sample(t);
                        next_sample -= (1.0 - triangle_amount) * next_blep_sample(t);
                        this_sample += triangle_step * this_integrated_blep_sample(t);
                        next_sample += triangle_step * next_integrated_blep_sample(t);
                        self.high = false;
                    }
                }
            }

            if sync && reset {
                self.slave_phase = Phase::from_cycles(reset_at * slave.cycles);
                self.high = false;
            }

            next_sample += naive_sample(
                self.slave_phase.to_f32(),
                pw,
                slope_up,
                slope_down,
                triangle_amount,
                square_amount,
            );
            self.previous_pw = pw;
            *sample = 2.0 * this_sample - 1.0;
        }
        self.next_sample = next_sample;
    }
}

#[inline]
fn naive_sample(
    phase: f32,
    pw: f32,
    slope_up: f32,
    slope_down: f32,
    triangle_amount: f32,
    square_amount: f32,
) -> f32 {
    let mut saw = phase;
    let square = if phase < pw { 0.0 } else { 1.0 };
    let triangle = if phase < pw {
        phase * slope_up
    } else {
        1.0 - (phase - pw) * slope_down
    };
    saw += (square - saw) * square_amount;
    saw += (triangle - saw) * triangle_amount;
    saw
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::macro_oscillator::exact_time::{assert_on_time, note_57, run, TEN_SECONDS};

    #[test]
    fn a_held_note_keeps_exact_time() {
        let cycles = note_57();
        let mut free = VariableShapeOscillator::new();
        free.render(false, 0.0, cycles, 0.5, 0.5, &mut [0.0; 12]);
        let start = free.slave_phase.cycles();
        run(TEN_SECONDS, |out| {
            free.render(false, 0.0, cycles, 0.5, 0.5, out)
        });
        assert_on_time("free", free.slave_phase, start, cycles, TEN_SECONDS);

        // Synced, the master keeps the time and resets the slave to it
        // every cycle.
        let mut synced = VariableShapeOscillator::new().with_master_phase(0.25);
        synced.render(true, cycles, cycles, 0.5, 0.5, &mut [0.0; 12]);
        let start = synced.master_phase.cycles();
        run(TEN_SECONDS, |out| {
            synced.render(true, cycles, cycles, 0.5, 0.5, out)
        });
        assert_on_time("master", synced.master_phase, start, cycles, TEN_SECONDS);
        assert_on_time("slave", synced.slave_phase, start, cycles, TEN_SECONDS);
    }
}
