//! The reverb's signal path: a multichannel diffuser feeding a feedback
//! delay network.
//!
//! Both stages work on eight channels at once. The diffuser (after
//! Signalsmith, "Let's write a reverb", 2021) runs four stages of short
//! per-channel delays, a polarity pattern and a Hadamard mix (normalised
//! once, after the last stage), so one input sample leaves as a dense cloud
//! of echoes: the early reflections. The feedback network (Stautner & Puckette, 1982; Jot &
//! Chaigne, 1991) recirculates that cloud through eight delay lines of
//! unrelated lengths, mixed by a Householder reflection, which is lossless,
//! so each line's own gain alone sets how fast the tail decays.

use crate::dsp::{Damper, DelayLine};

use super::tuning::{blend, Tuning};

/// Channels in the diffuser and lines in the feedback network.
pub(super) const CHANNELS: usize = 8;
/// Diffusion stages, each longer than the last.
pub(super) const STAGES: usize = 4;

/// One sample of every channel.
pub(super) type Frame = [f32; CHANNELS];

/// Below this a recirculating value is flushed to zero, so a long decay
/// never slows the audio thread with subnormal arithmetic.
const SUBNORMAL_FLUSH: f32 = 1.0e-20;

/// Which channels each diffusion stage inverts before mixing. Without the
/// inversions the Hadamard mix of a signal arriving on every channel at once
/// would gather it back onto one channel.
const POLARITY: [Frame; STAGES] = [
    [1.0, -1.0, 1.0, 1.0, 1.0, -1.0, -1.0, 1.0],
    [-1.0, 1.0, -1.0, -1.0, 1.0, -1.0, 1.0, -1.0],
    [1.0, -1.0, -1.0, -1.0, 1.0, -1.0, 1.0, 1.0],
    [-1.0, -1.0, -1.0, -1.0, 1.0, -1.0, -1.0, 1.0],
];

/// An 8-point Hadamard transform, in place and unscaled: every output hears
/// every input at the same level. Each pass multiplies the frame's energy
/// by [`CHANNELS`]; the diffuser takes that out once, after its last stage
/// (see [`DIFFUSER_SCALE`]), rather than scaling every stage.
#[inline]
fn hadamard(frame: &mut Frame) {
    let mut span = 1;
    while span < CHANNELS {
        for start in (0..CHANNELS).step_by(span * 2) {
            for i in start..start + span {
                let (a, b) = (frame[i], frame[i + span]);
                frame[i] = a + b;
                frame[i + span] = a - b;
            }
        }
        span *= 2;
    }
}

/// Undoes the gain of [`STAGES`] unscaled Hadamard passes: each scales the
/// frame's energy by [`CHANNELS`], so together they need (1/√N)^STAGES,
/// which is a whole power of 1/N for an even number of stages.
const DIFFUSER_SCALE: f32 = {
    let mut scale = 1.0;
    let mut pass = 0;
    while pass < STAGES / 2 {
        scale /= CHANNELS as f32;
        pass += 1;
    }
    scale
};
const _: () = assert!(
    STAGES.is_multiple_of(2),
    "DIFFUSER_SCALE needs an even number of stages"
);

/// A Householder reflection, in place: each channel minus 2/N of their sum.
/// Lossless (orthogonal) and dense, and it costs one sum rather than a
/// matrix multiply.
#[inline]
fn householder(frame: &mut Frame) {
    let shared = frame.iter().sum::<f32>() * (2.0 / CHANNELS as f32);
    for value in frame.iter_mut() {
        *value -= shared;
    }
}

/// The weighted sum of a frame's channels.
#[inline]
pub(super) fn tap(frame: &Frame, weights: &Frame) -> f32 {
    frame.iter().zip(weights).map(|(x, w)| x * w).sum()
}

/// Delay lines long enough for every offset any tuning can ask of them.
fn lines(capacities: &[usize; CHANNELS]) -> [DelayLine; CHANNELS] {
    std::array::from_fn(|ch| DelayLine::new(capacities[ch]))
}

/// The diffuser: [`STAGES`] stages of delay, polarity and Hadamard mix.
/// Lossless: what leaves it carries the energy that went in.
pub(super) struct Diffuser {
    stages: [[DelayLine; CHANNELS]; STAGES],
}

impl Diffuser {
    /// A diffuser whose stage `s`, channel `ch` holds `capacity[s][ch]`
    /// samples.
    pub(super) fn new(capacity: &[[usize; CHANNELS]; STAGES]) -> Self {
        Self {
            stages: std::array::from_fn(|stage| lines(&capacity[stage])),
        }
    }

    /// The longest a sample takes to pass through every stage: once its
    /// input has been silent this long, every line holds only zeros.
    pub(super) fn longest_pass(&self) -> usize {
        (self.stages.iter())
            .map(|lines| lines.iter().map(DelayLine::len).max().unwrap_or(0))
            .sum()
    }

    /// Empties every line, in the same time however long they are; read
    /// and written `EMPTIED` until [`Self::is_whole`].
    pub(super) fn clear(&mut self) {
        self.stages
            .iter_mut()
            .flatten()
            .for_each(DelayLine::clear_lazily);
    }

    /// Whether every line refilled since it was emptied.
    pub(super) fn is_whole(&self) -> bool {
        self.stages.iter().flatten().all(DelayLine::is_whole)
    }

    /// Diffuses `frame` in place, reading under `to` with weight `s` and
    /// under `from` for the rest; `EMPTIED` while a line refills.
    #[inline]
    pub(super) fn process<const EMPTIED: bool>(
        &mut self,
        frame: &mut Frame,
        from: &Tuning,
        to: &Tuning,
        s: f32,
    ) {
        let settled = s >= 1.0;
        for (stage, lines) in self.stages.iter_mut().enumerate() {
            let offsets = &to.diffusion[stage];
            for (ch, line) in lines.iter_mut().enumerate() {
                let new = line.read_as::<EMPTIED>(offsets[ch]);
                let delayed = if settled {
                    new
                } else {
                    blend(
                        s,
                        || line.read_as::<EMPTIED>(from.diffusion[stage][ch]),
                        new,
                    )
                };
                line.write_as::<EMPTIED>(frame[ch]);
                frame[ch] = delayed * POLARITY[stage][ch];
            }
            hadamard(frame);
        }
        for value in frame.iter_mut() {
            *value *= DIFFUSER_SCALE;
        }
    }
}

/// The feedback delay network: [`CHANNELS`] lines, each with its own
/// decay gain and a one-pole lowpass, recirculated through a Householder
/// reflection.
pub(super) struct FeedbackNetwork {
    lines: [DelayLine; CHANNELS],
    dampers: [Damper; CHANNELS],
}

impl FeedbackNetwork {
    /// A network whose line `ch` holds `capacity[ch]` samples.
    pub(super) fn new(capacity: &[usize; CHANNELS]) -> Self {
        Self {
            lines: lines(capacity),
            dampers: std::array::from_fn(|_| Damper::new()),
        }
    }

    /// The longest a sample stays in one of its lines.
    pub(super) fn longest_line(&self) -> usize {
        self.lines.iter().map(DelayLine::len).max().unwrap_or(0)
    }

    /// Whether every damper holds exactly zero.
    pub(super) fn dampers_silent(&self) -> bool {
        self.dampers.iter().all(|damper| damper.state() == 0.0)
    }

    /// Empties every line and damper, in the same time however long the
    /// lines are; read and written `EMPTIED` until [`Self::is_whole`].
    pub(super) fn clear(&mut self) {
        self.lines.iter_mut().for_each(DelayLine::clear_lazily);
        self.dampers.iter_mut().for_each(Damper::reset);
    }

    /// Whether every line refilled since it was emptied.
    pub(super) fn is_whole(&self) -> bool {
        self.lines.iter().all(DelayLine::is_whole)
    }

    /// Feeds `input` into the network and returns what each line puts out
    /// this sample, decayed and damped (the tail before it is tapped for
    /// the outputs), and the loudest it wrote into a line; `EMPTIED` while
    /// a line refills.
    #[inline]
    pub(super) fn process<const EMPTIED: bool>(
        &mut self,
        input: &Frame,
        from: &Tuning,
        to: &Tuning,
        s: f32,
        damping: f32,
    ) -> (Frame, f32) {
        let mut out = [0.0; CHANNELS];
        let settled = s >= 1.0;
        for (ch, line) in self.lines.iter().enumerate() {
            // The gain goes on before the damper, which is linear, so the
            // two tunings blend before the filter sees them.
            let new = line.read_as::<EMPTIED>(to.lines[ch]) * to.gains[ch];
            let decayed = if settled {
                new
            } else {
                blend(
                    s,
                    || line.read_as::<EMPTIED>(from.lines[ch]) * from.gains[ch],
                    new,
                )
            };
            out[ch] = self.dampers[ch].tick(decayed, damping);
        }
        let mut feedback = out;
        householder(&mut feedback);
        let mut loudest = 0.0f32;
        for ch in 0..CHANNELS {
            let value = feedback[ch] + input[ch];
            let value = if value.abs() < SUBNORMAL_FLUSH {
                0.0
            } else {
                value
            };
            loudest = loudest.max(value.abs());
            self.lines[ch].write_as::<EMPTIED>(value);
        }
        (out, loudest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn energy(frame: &Frame) -> f32 {
        frame.iter().map(|x| x * x).sum()
    }

    #[test]
    fn both_mixes_keep_a_frames_energy() {
        let frame: Frame = [0.3, -1.0, 0.25, 0.8, 0.0, -0.4, 0.9, 0.1];
        let mut mixed = frame;
        hadamard(&mut mixed);
        let scaled = energy(&mixed) / CHANNELS as f32;
        assert!((scaled - energy(&frame)).abs() < 1e-5);
        let mut reflected = frame;
        householder(&mut reflected);
        assert!((energy(&reflected) - energy(&frame)).abs() < 1e-5);
    }

    #[test]
    fn the_diffuser_keeps_an_impulses_energy() {
        let tuning = Tuning::new(48_000, 0.5, 0.5, false);
        let largest = Tuning::largest(48_000);
        let capacity = largest
            .diffusion
            .map(|stage| stage.map(|offset| offset + 1));
        let longest: usize = (0..STAGES)
            .map(|stage| tuning.diffusion[stage].iter().max().unwrap())
            .sum();
        for ch in [0, 5] {
            let mut diffuser = Diffuser::new(&capacity);
            let mut energy_out = 0.0;
            for i in 0..=longest {
                let mut frame = [0.0; CHANNELS];
                if i == 0 {
                    frame[ch] = 1.0;
                }
                diffuser.process::<false>(&mut frame, &tuning, &tuning, 1.0);
                energy_out += energy(&frame);
            }
            assert!(
                (energy_out - 1.0).abs() < 1e-4,
                "channel {ch}: {energy_out}"
            );
        }
    }

    #[test]
    fn the_hadamard_mix_spreads_one_channel_over_all() {
        let mut frame = [0.0; CHANNELS];
        frame[3] = 1.0;
        hadamard(&mut frame);
        assert!(frame.iter().all(|x| x.abs() == 1.0), "{frame:?}");
    }
}
