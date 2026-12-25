//! A narrowed range holds numbers alone, and only while it is set; reading
//! and changing one never allocates once there is room.

use super::*;
use crate::alloc_counter::allocator_events;

const LEVEL: ControlIndex = ControlIndex(1);

#[test]
fn a_range_holds_a_number_until_it_is_lifted() {
    let ranges = Narrowed::default();
    let held = |value| ranges.hold(LEVEL, RtValue::F32(value));
    ranges.set(LEVEL, Some((0.0, 1.0)));
    assert_eq!(held(5.0), RtValue::F32(5.0), "no room was made");
    assert!(!ranges.any());

    ranges.make_room(2);
    assert_eq!((ranges.get(LEVEL), held(5.0)), (None, RtValue::F32(5.0)));
    let ((), allocs, frees) = allocator_events(|| {
        ranges.set(LEVEL, Some((-1.0, 1.0)));
        assert_eq!(ranges.get(LEVEL), Some((-1.0, 1.0)));
        for (written, want) in [(5.0, 1.0), (-5.0, -1.0), (0.25, 0.25)] {
            assert_eq!(held(written), RtValue::F32(want));
        }
        // One value, and past the table.
        ranges.set(LEVEL, Some((0.5, 0.5)));
        assert_eq!(
            (held(0.0), held(1.0)),
            (RtValue::F32(0.5), RtValue::F32(0.5))
        );
        ranges.set(ControlIndex(2), Some((0.0, 1.0)));
    });
    assert_eq!((allocs, frees), (0, 0));
    assert_eq!(ranges.get(ControlIndex(0)), None, "its neighbor");
    assert_eq!(ranges.hold(LEVEL, RtValue::I32(7)), RtValue::I32(7));

    ranges.set(LEVEL, None);
    assert_eq!((ranges.get(LEVEL), held(5.0)), (None, RtValue::F32(5.0)));
}
