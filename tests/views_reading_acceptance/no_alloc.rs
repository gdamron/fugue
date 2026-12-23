//! `take_view_reading` performs no heap allocation and no free on
//! the calling thread, with a clock that exists, one that does not, and None.

use super::support::*;
use fugue::ViewReading;

#[path = "../support/counting_alloc.rs"]
mod counting_alloc;

use counting_alloc::measured;

#[test]
fn reading_views_does_not_allocate_or_free() {
    let mut engine = engine(12.0);
    for clock in [Some(CLOCK), Some("no_such_clock"), None] {
        // Repeat, as a player does many times a second, with output between.
        for round in 0..20 {
            render(&mut engine, 480 + round * 17, 128);
            let (reading, counts) = measured(|| engine.take_view_reading(clock));
            assert_eq!(counts, (0, 0), "{clock:?} round {round}");
            let reading: ViewReading = reading.expect("a piece is loaded");
            assert!(reading.levels.frames > 0);
        }
    }
}

#[test]
fn reading_views_without_rendering_does_not_allocate_or_free() {
    // Back to back reads (an empty stretch) take the same path.
    let mut engine = engine(-9.0);
    render(&mut engine, 4_800, 256);
    for clock in [Some(CLOCK), Some("no_such_clock"), None, Some(CLOCK)] {
        let (reading, counts) = measured(|| engine.take_view_reading(clock));
        assert_eq!(counts, (0, 0), "{clock:?}");
        assert!(reading.is_some());
    }
}
