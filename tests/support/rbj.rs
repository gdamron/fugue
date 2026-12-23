//! The RBJ Audio EQ Cookbook biquads (Q form), as references.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Bell,
    LowShelf,
    HighShelf,
    Notch,
}

/// The feedforward and feedback coefficients of the design with center or
/// corner `f0`, `db_gain` and `q`, neither divided by the first feedback one.
pub fn coefficients(rate: u32, kind: Kind, f0: f64, db_gain: f64, q: f64) -> ([f64; 3], [f64; 3]) {
    let a = 10f64.powf(db_gain / 40.0);
    let w0 = 2.0 * PI * f0 / f64::from(rate);
    let (cw, alpha) = (w0.cos(), w0.sin() / (2.0 * q));
    let sa = 2.0 * a.sqrt() * alpha;
    match kind {
        Kind::Bell => (
            [1.0 + alpha * a, -2.0 * cw, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cw, 1.0 - alpha / a],
        ),
        Kind::LowShelf => (
            [
                a * ((a + 1.0) - (a - 1.0) * cw + sa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
                a * ((a + 1.0) - (a - 1.0) * cw - sa),
            ],
            [
                (a + 1.0) + (a - 1.0) * cw + sa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cw),
                (a + 1.0) + (a - 1.0) * cw - sa,
            ],
        ),
        Kind::HighShelf => (
            [
                a * ((a + 1.0) + (a - 1.0) * cw + sa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
                a * ((a + 1.0) + (a - 1.0) * cw - sa),
            ],
            [
                (a + 1.0) - (a - 1.0) * cw + sa,
                2.0 * ((a - 1.0) - (a + 1.0) * cw),
                (a + 1.0) - (a - 1.0) * cw - sa,
            ],
        ),
        Kind::Notch => ([1.0, -2.0 * cw, 1.0], [1.0 + alpha, -2.0 * cw, 1.0 - alpha]),
    }
}
