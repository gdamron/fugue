//! One-pole lowpass filter.

/// One-pole lowpass filter (damper).
///
/// A simple first-order IIR filter useful for high-frequency damping in
/// feedback paths, input bandwidth control, and parameter smoothing.
#[derive(Default)]
pub struct Damper {
    state: f32,
}

impl Damper {
    /// Creates a new damper with zero initial state.
    pub fn new() -> Self {
        Self { state: 0.0 }
    }

    /// The value it holds: its last output.
    #[inline]
    pub fn state(&self) -> f32 {
        self.state
    }

    /// Empties it, as if it had only ever been fed silence.
    #[inline]
    pub fn reset(&mut self) {
        self.state = 0.0;
    }

    /// Processes one sample.
    ///
    /// `coeff` controls the damping amount: 0.0 = no filtering (pass-through),
    /// 1.0 = full damping (output approaches DC).
    #[inline]
    pub fn tick(&mut self, input: f32, coeff: f32) -> f32 {
        self.state = input * (1.0 - coeff) + self.state * coeff;
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_passes_everything_at_0_and_holds_at_1() {
        let mut damper = Damper::new();
        assert_eq!(damper.tick(0.8, 0.0), 0.8);
        assert_eq!(damper.tick(-0.3, 1.0), 0.8);
    }

    #[test]
    fn it_closes_on_a_steady_input_by_the_same_share_each_frame() {
        let mut damper = Damper::new();
        let out: Vec<f32> = (0..3).map(|_| damper.tick(1.0, 0.5)).collect();
        assert_eq!(out, [0.5, 0.75, 0.875]);
        assert_eq!(damper.state(), 0.875);
        damper.reset();
        assert_eq!(damper.tick(0.0, 0.5), 0.0);
    }
}
