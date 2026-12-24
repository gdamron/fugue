//! Schroeder allpass filter.

use super::DelayLine;

/// Schroeder allpass filter with configurable feedback coefficient.
///
/// Used as a diffuser in reverb algorithms. Passes all frequencies at
/// equal amplitude but shifts their phase, creating temporal smearing
/// without coloring the spectrum.
pub struct Allpass {
    delay: DelayLine,
    size: usize,
    coeff: f32,
}

impl Allpass {
    /// An allpass over a line of `size` frames, whose echoes come `size - 1`
    /// frames apart. `coeff` is fed back at `-coeff` and forward at
    /// `+coeff`: a source that feeds forward `-g` and back `+g` takes `-g`.
    pub fn new(size: usize, coeff: f32) -> Self {
        Self {
            delay: DelayLine::new(size.max(1)),
            size: size.max(1),
            coeff,
        }
    }

    /// Processes one sample through the allpass filter.
    #[inline]
    pub fn tick(&mut self, input: f32) -> f32 {
        let delayed = self.delay.read(self.size - 1);
        let w = input - delayed * self.coeff;
        let output = delayed + w * self.coeff;
        self.delay.write_and_advance(w);
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An impulse comes out at once by `-(-c)`, then every three frames,
    /// `1 - c²` at first and `-c` of the last each time: all its energy,
    /// spread in time.
    #[test]
    fn an_impulse_keeps_its_energy_spread_in_time() {
        let mut allpass = Allpass::new(4, 0.5);
        let out: Vec<f32> = (0..400)
            .map(|i| allpass.tick(if i == 0 { 1.0 } else { 0.0 }))
            .collect();
        assert_eq!(out[..5], [0.5, 0.0, 0.0, 0.75, 0.0]);
        assert_eq!(out[6], -0.375);
        let energy: f32 = out.iter().map(|x| x * x).sum();
        assert!((energy - 1.0).abs() < 1e-5, "{energy}");
    }
}
