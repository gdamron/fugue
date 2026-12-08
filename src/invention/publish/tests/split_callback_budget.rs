//! A callback split into segments by a timed write keeps one warm-up
//! budget (see `crate::invention::development::rest::budget`): the room
//! an instance that wakes in one segment leaves is not spent again by
//! another that rests and wakes in a later one.

use super::request_beats::{beat_rig, level_change, render_counted};
use super::timed_writes::level_at;
use crate::invention::development::rest::budget::scopes_entered;
use crate::invention::publish::WriteTime;

#[test]
fn a_callback_split_by_a_timed_write_keeps_one_warm_up_budget() {
    let mut rig = beat_rig(97.0);
    let start = rig.graph.current_sample;
    level_at(&rig, 0.5, WriteTime::AtSample(start + 30)).unwrap();
    let before = scopes_entered();
    let out = render_counted(&mut rig, 1);
    assert_eq!(level_change(&out, 0.5), Some(30), "split at frame 30");
    assert_eq!(scopes_entered() - before, 1, "one budget for the callback");
}
