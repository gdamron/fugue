//! A top-level scheduler is played by the graph's request drain, offline
//! and live alike: the curated example renders the same samples both ways.

#[path = "support/either_way.rs"]
mod either_way;

use either_way::{Rig, BLOCK, MODES, RATE};

#[test]
fn the_curated_example_plays_the_same_samples_offline_and_live() {
    let doc = include_str!("../examples/control_scheduler.json");
    let doc = serde_json::from_str(doc).unwrap();
    // 40 beats at 120 bpm, then 90: past the tempo change at step 24 and
    // both hairpins.
    let frames = (RATE as usize * 22).next_multiple_of(BLOCK);
    let [offline, live] = MODES.map(|mode| Rig::start(mode, &doc).interleaved(frames));
    assert!(offline.iter().any(|&sample| sample != 0.0));
    let first = offline.iter().zip(&live).position(|(a, b)| a != b);
    assert_eq!(first, None, "offline and live differ from this sample on");
}
