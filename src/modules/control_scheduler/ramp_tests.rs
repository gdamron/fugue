use super::*;

#[test]
fn ramp_value_is_finite_and_monotonic_between_the_extremes() {
    for (from, to) in [(f32::MIN, f32::MAX), (f32::MAX, f32::MIN)] {
        assert_eq!(ramp_value(from, to, 0.0), from);
        assert_eq!(ramp_value(from, to, 1.0), to);
        let mut last = from;
        for i in 0..=1024 {
            let value = ramp_value(from, to, i as f32 / 1024.0);
            assert!(value.is_finite());
            assert!(value >= from.min(to) && value <= from.max(to));
            if to > from {
                assert!(value >= last);
            } else {
                assert!(value <= last);
            }
            last = value;
        }
    }
}

#[test]
fn ramp_value_matches_the_f32_formula_for_typical_ranges() {
    // Levels, pans, frequencies, decibels and tempos, in both directions.
    let ranges = [
        (0.0_f32, 1.0_f32),
        (1.0, 0.0),
        (0.2, 2.0),
        (-1.0, 1.0),
        (20.0, 20_000.0),
        (440.0, 220.0),
        (-60.0, 0.0),
        (60.0, 180.0),
        (120.0, 90.0),
    ];
    for (from, to) in ranges {
        let tolerance = 2.0 * f32::EPSILON * from.abs().max(to.abs());
        for i in 0..=1000 {
            let progress = i as f32 / 1000.0;
            let previous = from + (to - from) * progress;
            let value = ramp_value(from, to, progress);
            assert!(
                (value - previous).abs() <= tolerance,
                "{} -> {} at {}: {} vs {}",
                from,
                to,
                progress,
                value,
                previous
            );
        }
    }
}
