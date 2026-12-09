//! Ported from Mutable Instruments' `rings/dsp/string.cc` and `string.h`
//! (MIT, Copyright 2015 Emilie Gillet), adapted to Fugue: delay lines sized
//! for the sample rate, the loss calibrated in seconds, the damping filter's
//! delay compensated exactly for its warped phase, the stiffness allpass
//! always running so dispersion can fade in without a click, the
//! fundamental kept in tune when the string is stiff or its bridge curved
//! (the reference lets both sharpen it), a silent string starting at its
//! settings instead of gliding to them, and no infinite sustain. See
//! THIRD_PARTY_NOTICES.md.
//!
//! A plucked string: a delay line one period long with a loss filter in
//! the loop. With dispersion, an allpass in the loop stretches the upper
//! partials (a stiff, piano-like string), noise in the delay wobbles them,
//! and a curved bridge makes them buzz.

use std::f32::consts::PI;

use crate::dsp::{exp2, tan_quarter_turn, DcBlocker, DelayLine, Rng, Svf};

use super::t60_seconds;

/// The longest period: long enough for a string at the `frequency`
/// control's lowest 20 Hz, where the reference's 2048 samples at 48 kHz
/// stop at about 23.5 Hz.
const PERIOD_SECONDS: f32 = 0.0525;
/// How much longer than the longest period the delay line is: a curved
/// bridge leads the fundamental by up to an eighth of a period at 20 Hz
/// and stretches the delay by up to 3% as it buzzes, which the line takes
/// up.
const LINE_PER_PERIOD: f32 = 1.17;
/// The corner of the DC blocker a curved bridge puts in the loop.
const BRIDGE_DC_HZ: f32 = 20.0;
/// The shortest delay a read or the allpass may use.
const MIN_DELAY: f32 = 4.0;

/// The string's loss filter: a three-tap low-pass whose gain at DC is the
/// per-period loss, gliding across each block.
#[derive(Default)]
struct DampingFilter {
    x1: f32,
    x2: f32,
    brightness: f32,
    brightness_step: f32,
    damping: f32,
    damping_step: f32,
}

impl DampingFilter {
    fn configure(&mut self, damping: f32, brightness: f32, frames: usize) {
        let step = 1.0 / frames.max(1) as f32;
        self.damping_step = (damping - self.damping) * step;
        self.brightness_step = (brightness - self.brightness) * step;
    }

    /// Moves to `damping` and `brightness` at once.
    fn jump(&mut self, damping: f32, brightness: f32) {
        (self.damping, self.damping_step) = (damping, 0.0);
        (self.brightness, self.brightness_step) = (brightness, 0.0);
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let h0 = (1.0 + self.brightness) * 0.5;
        let h1 = (1.0 - self.brightness) * 0.25;
        let y = self.damping * (h0 * self.x1 + h1 * (x + self.x2));
        self.x2 = self.x1;
        self.x1 = x;
        self.brightness += self.brightness_step;
        self.damping += self.damping_step;
        y
    }
}

/// One block's settings for a string.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StringSettings {
    /// Below 0 the bridge curves (buzz), above 0 the string stiffens.
    pub dispersion: f32,
    pub brightness: f32,
    pub damping: f32,
    pub position: f32,
}

/// A value spread linearly over a block, starting where the last ended.
#[derive(Clone, Copy, Default)]
struct Glide {
    value: f32,
    step: f32,
}

impl Glide {
    /// Heads for `target` over `frames`, or lands there now when `jump`.
    fn start(&mut self, target: f32, frames: usize, jump: bool) {
        if jump {
            self.value = target;
        }
        self.step = (target - self.value) / frames.max(1) as f32;
    }

    #[inline]
    fn next(&mut self) -> f32 {
        self.value += self.step;
        self.value
    }
}

/// One string.
pub(crate) struct KarplusString {
    sample_rate: f32,
    dispersive: bool,
    line: DelayLine,
    /// The stiffness allpass's own delay (one sample when not dispersive).
    stretch: DelayLine,
    delay: Glide,
    position: Glide,
    dispersion: Glide,
    compensation: Glide,
    damping_filter: DampingFilter,
    loop_filter: Svf,
    dc_blocker: DcBlocker,
    rng: Rng,
    dispersion_noise: f32,
    curved_bridge: f32,
    /// The frequency the string is playing, for a glide to a new one.
    frequency: f32,
    /// How much longer than the delays' lengths the loop delays the
    /// fundamental (the stiffness allpass holds it back, a curved bridge's
    /// DC blocker moves it ahead). The main delay takes it up, so the
    /// string stays in tune.
    loop_excess: Glide,
    /// The excess last worked out, and the period, loop and dispersion it
    /// is for.
    excess: f32,
    excess_key: (u32, u32, u32),
    /// Whether the string holds nothing (new or reset): its next block
    /// starts at its settings instead of gliding to them from stale ones,
    /// which would fade a pluck in.
    empty: bool,
}

impl KarplusString {
    pub(crate) fn new(sample_rate: u32, dispersive: bool, seed: u64) -> Self {
        let rate = sample_rate.max(1) as f32;
        let length = (PERIOD_SECONDS * LINE_PER_PERIOD * rate).ceil() as usize + 4;
        let mut string = Self {
            sample_rate: rate,
            dispersive,
            line: DelayLine::new(length),
            stretch: DelayLine::new(if dispersive { length / 2 } else { 1 }),
            delay: Glide::default(),
            position: Glide::default(),
            dispersion: Glide::default(),
            compensation: Glide::default(),
            damping_filter: DampingFilter::default(),
            loop_filter: Svf::new(sample_rate, rate * 0.25, 0.5),
            dc_blocker: DcBlocker::with_cutoff(sample_rate, BRIDGE_DC_HZ),
            rng: Rng::new(seed),
            dispersion_noise: 0.0,
            curved_bridge: 0.0,
            frequency: 220.0 / rate,
            loop_excess: Glide::default(),
            excess: 0.0,
            excess_key: (u32::MAX, u32::MAX, u32::MAX),
            empty: true,
        };
        string.delay.value = 1.0 / string.frequency;
        string
    }

    /// The frequency the string glides to, as a fraction of the sample rate;
    /// `glide` 1 jumps there, smaller values move part of the way each block.
    pub(crate) fn glide_to(&mut self, frequency: f32, glide: f32) {
        self.frequency += glide * (frequency - self.frequency);
    }

    /// The most frames a sound can take to come round the loop: what it
    /// holds can stay out of earshot that long before it plays again.
    pub(crate) fn longest_pass(&self) -> usize {
        self.line.len() + self.stretch.len()
    }

    /// Silences the string at once.
    pub(crate) fn reset(&mut self) {
        clear(&mut self.line);
        clear(&mut self.stretch);
        self.damping_filter = DampingFilter::default();
        self.loop_filter.reset();
        self.dc_blocker.reset();
        self.dispersion_noise = 0.0;
        self.curved_bridge = 0.0;
        self.empty = true;
    }

    /// Plays one block: `input` excites the string, its sound is added into
    /// `out` and its pickup at `position` into `aux`. Returns the largest
    /// sample written into the loop, for telling when it has fallen quiet.
    pub(crate) fn process(
        &mut self,
        settings: &StringSettings,
        input: &[f32],
        out: &mut [f32],
        aux: &mut [f32],
    ) -> f32 {
        self.frequency = self.frequency.clamp(1.0e-5, 0.49);
        let frames = input.len().min(out.len()).min(aux.len());
        let longest = (PERIOD_SECONDS * self.sample_rate).ceil();
        let delay = (1.0 / self.frequency).clamp(MIN_DELAY, longest);
        let clamped_position = 0.5 - 0.98 * (settings.position.clamp(0.0, 1.0) - 0.5).abs();
        let jump = std::mem::take(&mut self.empty);
        self.delay.start(delay, frames, jump);
        self.position.start(clamped_position, frames, jump);
        let dispersion = if self.dispersive {
            settings.dispersion.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.dispersion.start(dispersion, frames, jump);

        let damping = settings.damping.clamp(0.0, 1.0);
        let brightness_control = settings.brightness.clamp(0.0, 1.0);
        // The loss per period that makes the fundamental fall 60 dB in the
        // stated time.
        let t60 = t60_seconds(damping) * self.sample_rate;
        let damping_coefficient = exp2((-10.0 * delay / t60).max(-127.0 / 12.0));
        let brightness = brightness_control * brightness_control;
        let noise_filter = exp2((brightness_control - 1.0) * 4.0);
        let cutoff_semitones = (24.0 + damping * damping * 48.0 + brightness * 24.0).min(84.0);
        let cutoff = self.frequency * exp2(cutoff_semitones / 12.0);
        self.loop_filter.set(cutoff * self.sample_rate, 0.5);
        // The cutoff the filter took: it stops short of half the rate, and
        // the line below is shortened for where the filter really is.
        let cutoff = self.loop_filter.cutoff() / self.sample_rate;
        if jump {
            self.damping_filter.jump(damping_coefficient, brightness);
        }
        self.damping_filter
            .configure(damping_coefficient, brightness, frames);
        // The loop filter delays the fundamental by its phase: a critically
        // damped two-pole low-pass shifts it by 2·atan(Ω), Ω the warped
        // ratio of the pitch to the cutoff. Shorten the line to match.
        let omega = tan_quarter_turn(PI * self.frequency) / tan_quarter_turn(PI * cutoff);
        self.compensation
            .start(1.0 - omega.atan() / PI, frames, jump);
        if self.dispersive {
            let loop_delay = delay * (1.0 - omega.atan() / PI) - 1.0;
            // Worked out again only when the loop or its dispersion moves,
            // and at the pitch the loop plays: its period stops at the
            // line's ends, however far the frequency goes.
            let key = (delay.to_bits(), loop_delay.to_bits(), dispersion.to_bits());
            if key != self.excess_key {
                self.excess_key = key;
                let pitch = 1.0 / delay;
                self.excess = self.allpass_excess_at(pitch, loop_delay, dispersion)
                    - self.bridge_lead_at(pitch, dispersion);
            }
            self.loop_excess.start(self.excess, frames, jump);
        }

        let mut largest = 0.0f32;
        for i in 0..frames {
            let period = self.delay.next();
            let comb_delay = period * self.position.next();
            // The loss filter's own one sample, then the loop filter's phase.
            let mut delay = period * self.compensation.next() - 1.0;
            let mut s = if self.dispersive {
                self.disperse(&mut delay, noise_filter)
            } else {
                self.line.read_fractional(delay)
            };
            s += input[i];
            s = self.damping_filter.process(s);
            s = self.loop_filter.process(s).lowpass;
            self.line.write_and_advance(s);
            largest = largest.max(s.abs());
            out[i] += s;
            aux[i] += self.line.read_fractional(comb_delay.max(1.0));
        }
        largest
    }

    /// Reads the line through the stiffness allpass, with the dispersion
    /// noise and the bridge's curve.
    #[inline]
    fn disperse(&mut self, delay: &mut f32, noise_filter: f32) -> f32 {
        let noise = self.rng.bipolar() / (0.2 + noise_filter);
        self.dispersion_noise += noise_filter * (noise - self.dispersion_noise);

        let dispersion = self.dispersion.next();
        let stretch_point = if dispersion <= 0.0 {
            0.0
        } else {
            dispersion * (2.0 - dispersion) * 0.475
        };
        let noise_amount = if dispersion > 0.75 {
            let n = 4.0 * (dispersion - 0.75);
            n * n * 0.025
        } else {
            0.0
        };
        let curving = (-dispersion).max(0.0);
        let ap_gain = -0.618 * dispersion / (0.15 + dispersion.abs());
        *delay *= 1.0 + self.dispersion_noise * noise_amount
            - self.curved_bridge * curving * curving * 0.01;

        // The allpass always runs, at least its shortest delay, so that it
        // holds the string's recent past when dispersion fades in. Below
        // that it fades its gain out instead of switching off.
        let raw = *delay * stretch_point;
        // Whole samples, so the main read takes up the fraction and the
        // loop keeps its full length.
        let ap_delay = raw
            .max(MIN_DELAY)
            .min((self.stretch.len() - 1) as f32)
            .floor();
        let ap_gain = ap_gain * (raw / MIN_DELAY).min(1.0);
        let main = (*delay - ap_delay - self.loop_excess.next()).max(1.0);
        let s = self.line.read_fractional(main);
        let read = self.stretch.read(ap_delay as usize);
        let write = s + ap_gain * read;
        self.stretch.write_and_advance(write);
        let mut s = read - ap_gain * write;

        let s_ac = self.dc_blocker.process(s);
        s += curving * (s_ac - s);
        let value = s.abs() - 0.025;
        let sign = if s > 0.0 { 1.0 } else { -1.5 };
        self.curved_bridge = (value.abs() + value) * sign;
        s
    }
}

impl KarplusString {
    /// How much longer than its length, in samples, the stiffness allpass
    /// delays a fundamental of `pitch` (a fraction of the sample rate) for
    /// a loop of `delay` samples at `dispersion`: its phase delay there,
    /// less its length. Worked out once per block.
    fn allpass_excess_at(&self, pitch: f32, delay: f32, dispersion: f32) -> f32 {
        if dispersion <= 0.0 {
            return 0.0;
        }
        let stretch_point = dispersion * (2.0 - dispersion) * 0.475;
        let raw = delay * stretch_point;
        let length = raw
            .max(MIN_DELAY)
            .min((self.stretch.len() - 1) as f32)
            .floor();
        let gain = -0.618 * dispersion / (0.15 + dispersion) * (raw / MIN_DELAY).min(1.0);
        // H = (z^-D - g) / (1 - g·z^-D), at the fundamental.
        let omega = 2.0 * PI * pitch;
        let (sin, cos) = (omega * length).sin_cos();
        // Its phase is -ωD - 2·atan2(g·sin ωD, 1 - g·cos ωD), unwrapped, so
        // a short loop (ωD past π) does not jump a whole period.
        2.0 * (gain * sin).atan2(1.0 - gain * cos) / omega
    }

    /// How far ahead, in samples, a curved bridge moves a fundamental of
    /// `pitch` (a fraction of the sample rate) at `dispersion` (below 0):
    /// the bridge mixes the loop with a DC-blocked copy of itself, whose
    /// phase leads most on low notes. Worked out once per block.
    fn bridge_lead_at(&self, pitch: f32, dispersion: f32) -> f32 {
        let curving = (-dispersion).max(0.0);
        if curving == 0.0 {
            return 0.0;
        }
        // The blocker is H = (1 - z^-1) / (1 - r·z^-1) and the bridge
        // (1 - c) + c·H. With s = sin(ω/2), 1 - cos ω is 2s²: exact where
        // the cosine itself is too close to 1 to subtract from.
        let pole = self.dc_blocker.pole();
        let omega = 2.0 * PI * pitch;
        let (sin, cos) = omega.sin_cos();
        let half = (0.5 * omega).sin();
        let versine = 2.0 * half * half;
        let norm = (1.0 - pole) * (1.0 - pole) + 2.0 * pole * versine;
        let real = (versine * (1.0 - pole * cos) + pole * sin * sin) / norm;
        let imaginary = sin * (1.0 - pole) / norm;
        (curving * imaginary).atan2(1.0 - curving + curving * real) / omega
    }
}

/// Zeroes `line` in place.
fn clear(line: &mut DelayLine) {
    for _ in 0..line.len() {
        line.write_and_advance(0.0);
    }
}

#[cfg(test)]
#[path = "string_tests.rs"]
mod tests;
