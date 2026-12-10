//! A count-only shrink in a render's status: a voice the shrink drops
//! counts as awake while it rings out and is not counted once it rests,
//! and the tails it retires count once, through the instance going too.

use super::tests::{engine, quiet, render, ringing, ringing_with, tails_after_a_block};
use super::tests::{BLOCK, SECOND};
use crate::RenderEngine;

/// Voices awake, voices resting and tails retired, as the status tells.
fn counts(engine: &RenderEngine) -> (u64, u64, u64) {
    let report = engine.status().render.unwrap();
    let (awake, resting) = (report.voices_awake, report.voices_resting);
    (awake, resting, report.tails_retired)
}

#[test]
fn a_voice_ringing_out_counts_awake_until_it_rests_and_its_tails_count_once() {
    let (mut shrunk, mut kept) = (engine(ringing(), false), engine(ringing(), false));
    // Just after the second strike (1.75 s), on voice 1, which rings out.
    let at = (SECOND * 9 / 5) / BLOCK * BLOCK;
    render(&mut shrunk, at);
    render(&mut kept, at);
    shrunk.reload(ringing_with(1, 220.0)).unwrap();
    let mut rested = false;
    // Until the next strike, at 4.25 s.
    for block in 0..(4 * SECOND - at) / BLOCK {
        render(&mut shrunk, BLOCK);
        render(&mut kept, BLOCK);
        let ((awake, resting, tails), unchanged) = (counts(&shrunk), counts(&kept));
        assert_eq!(awake, unchanged.0, "block {block}: awake");
        assert_eq!(tails, unchanged.2, "block {block}: tails retired");
        // Resting, the leaving voice is no longer counted.
        match resting + 1 == unchanged.1 {
            true => rested = true,
            false => assert_eq!(resting, unchanged.1, "block {block}: resting"),
        }
        assert!(
            !rested || resting + 1 == unchanged.1,
            "block {block}: rested"
        );
    }
    assert!(rested, "the leaving voice came to rest");
    let (_, _, tails) = counts(&shrunk);
    assert!(tails >= 2, "both strikes' tails retired");
    shrunk.reload(quiet()).unwrap();
    let (gone, own) = tails_after_a_block(&mut shrunk);
    assert_eq!(
        (gone, own),
        (tails, tails),
        "the instance goes, its tails kept"
    );
}
