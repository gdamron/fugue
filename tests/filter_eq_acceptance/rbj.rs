//! Magnitudes and band edges of the RBJ Audio EQ Cookbook biquads.

use crate::{amplitude_db, SR};
use std::f64::consts::PI;

#[path = "../support/rbj.rs"]
mod cookbook;

use cookbook::coefficients;
pub use cookbook::Kind;

/// |H(e^{jw})| in dB at `freq` for the RBJ design with `f0`, `db_gain`, `q`.
pub fn magnitude_db(kind: Kind, f0: f64, db_gain: f64, q: f64, freq: f64) -> f64 {
    let (b, den) = coefficients(SR, kind, f0, db_gain, q);
    let w = 2.0 * PI * freq / f64::from(SR);
    // |c0 + c1 e^{-jw} + c2 e^{-2jw}|
    let mag = |c: [f64; 3]| {
        let re = c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos();
        let im = -c[1] * w.sin() - c[2] * (2.0 * w).sin();
        re.hypot(im)
    };
    amplitude_db(mag(b) / mag(den))
}

/// A bell's band edges: the analog half-gain points
/// f0·(√(1 + 1/(4Q²)) ± 1/(2Q)).
pub fn band_edges(f0: f64, q: f64) -> (f64, f64) {
    let root = (1.0 + 1.0 / (4.0 * q * q)).sqrt();
    (f0 * (root - 1.0 / (2.0 * q)), f0 * (root + 1.0 / (2.0 * q)))
}
