use fugue::dsp::{BandLimitedOscillator, Shape};

#[path = "../support/counting_alloc.rs"]
mod counting_alloc;

use counting_alloc::measured;

#[test]
fn running_oscillators_does_not_allocate() {
    let mut osc = BandLimitedOscillator::new();
    let mut peak = 0.0f32;
    let ((), counts) = measured(|| {
        for shape in [Shape::Sine, Shape::Saw, Shape::Pulse, Shape::Triangle] {
            // Ordinary, zero, over-Nyquist increments; pulse widths at both extremes.
            for (inc, width) in [(0.04, 0.5), (0.0, 0.5), (0.7, 0.5), (0.1, 0.0), (0.1, 1.0)] {
                for n in 0..2000 {
                    let v = match n % 7 {
                        0 => osc.next_synced(shape, inc, width, 0.3),
                        _ => osc.next(shape, inc, width),
                    };
                    peak = peak.max(v.abs());
                    let _ = (osc.phase(), osc.wrapped());
                }
            }
        }
        osc.reset();
    });
    assert_eq!(counts, (0, 0));
    assert!(peak.is_finite() && peak < 2.0);
}
