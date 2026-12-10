//! What the block that installs a count-only grow costs, against the block
//! that installs the same grow rebuilt fresh: the grow from 8 voices to 16
//! of the pad playing, each installed into a rig of its own. A bench, run
//! in a release build by hand:
//!
//! `cargo test --release --lib carry_cost -- --ignored --nocapture`

use std::time::{Duration, Instant};

use super::catalog_voice_count::playing;
use super::catalog_voices::VOICED;
use super::*;
use crate::invention::development::rest::RestingScope;

/// Rigs timed for each way, after as many to warm up.
const RUNS: usize = 41;

/// How long the block installing the grow takes, taking over the running
/// instance or not, and of that how long installing it takes (the take-over
/// included) before the block processes.
fn installing_block(carry: bool) -> (Duration, Duration) {
    let mut rig = playing(8);
    let built = rig.build("pad", VOICED, serde_json::json!({ "voice_count": 16 }));
    rig.live
        .edit(|change| {
            match carry {
                true => change.upsert_carried("pad", built),
                false => change.upsert("pad", built),
            }
            Ok(())
        })
        .unwrap();
    let (mut left, mut right) = ([0.0f32; 64], [0.0f32; 64]);
    let start = Instant::now();
    rig.graph.ensure_process_order();
    let installed = start.elapsed();
    rig.graph.process_block(&mut left, &mut right);
    (start.elapsed(), installed)
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
}

/// The median of each, the grow's at most twice the fresh rebuild's.
#[test]
#[ignore = "a bench: run in a release build"]
fn carry_cost() {
    for resting in [false, true] {
        let _on = RestingScope::enter(resting);
        let (mut carried, mut fresh) = (Vec::new(), Vec::new());
        let (mut carried_install, mut fresh_install) = (Vec::new(), Vec::new());
        for run in 0..2 * RUNS {
            // Alternated, so drift in the machine weighs on both alike.
            let (c, f) = (installing_block(true), installing_block(false));
            if run >= RUNS {
                carried.push(c.0);
                carried_install.push(c.1);
                fresh.push(f.0);
                fresh_install.push(f.1);
            }
        }
        let (carried, fresh) = (median(carried), median(fresh));
        let ratio = carried.as_secs_f64() / fresh.as_secs_f64();
        let (ci, fi) = (median(carried_install), median(fresh_install));
        println!(
            "resting {resting}: installing block carried {carried:?} (install {ci:?}), \
             fresh {fresh:?} (install {fi:?}), ratio {ratio:.2}"
        );
        assert!(ratio <= 2.0, "carried {carried:?} against fresh {fresh:?}");
    }
}
