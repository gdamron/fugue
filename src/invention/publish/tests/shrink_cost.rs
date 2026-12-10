//! What the pad costs after a count-only shrink lets its dropped voices
//! ring out, against the same notes on a pad that never changed, resting
//! on: while the dropped voices ring (against 16 voices that never
//! shrank), and once every one of them rests (against 8 voices that
//! never grew). A bench, run in a release build by hand:
//!
//! `cargo test --release --lib shrink_cost -- --ignored --nocapture`

use std::time::{Duration, Instant};

use super::catalog_voices::{pad_rig, VOICED};
use super::*;
use crate::invention::development::rest::RestingScope;
use crate::invention::development::DevelopmentModule;

/// Rigs timed for each way, after as many to warm up.
const RUNS: usize = 11;

/// Blocks timed in each phase.
const TIMED: usize = 1500;

/// Blocks between notes, each held half as long.
const NOTE_EVERY: usize = 400;

/// Blocks between the 16 notes struck before the shrink, so that every
/// one still sounds when it lands.
const STRUCK_EVERY: usize = 8;

/// The pad at `count` voices, its attack short enough that a short note
/// sounds through its release.
fn pad_at(count: usize) -> serde_json::Value {
    serde_json::json!({ "voice_count": count, "attack": 0.001 })
}

/// The pad at `count` voices, every one of 16 notes still sounding.
fn struck(count: usize) -> Rig {
    let mut rig = pad_rig();
    rig.render(1);
    let built = rig.build("pad", VOICED, pad_at(count));
    rig.live
        .edit(|change| {
            change.upsert("pad", built);
            change.connect(edge("pad", "audio", "dac", "audio"))
        })
        .unwrap();
    play(&mut rig, 16 * STRUCK_EVERY, 0, STRUCK_EVERY);
    rig
}

/// Plays `blocks` blocks of notes, a new one every `every` blocks from
/// note `first`.
fn play(rig: &mut Rig, blocks: usize, first: usize, every: usize) {
    for block in 0..blocks {
        let (note, at) = (first + block / every, block % every);
        if at == 0 {
            let frequency = 110.0 * (1.0 + (note % 12) as f32 / 12.0);
            rig.live.write_input("pad", "frequency", frequency).unwrap();
            rig.live.write_input("pad", "gate", 1.0).unwrap();
        } else if at == every / 2 {
            rig.live.write_input("pad", "gate", 0.0).unwrap();
        }
        rig.render(1);
    }
}

/// How long [`TIMED`] blocks of the same notes take.
fn timed(rig: &mut Rig, first: usize) -> Duration {
    let start = Instant::now();
    play(rig, TIMED, first, NOTE_EVERY);
    start.elapsed()
}

fn leaving(rig: &Rig) -> (usize, usize) {
    let pad = rig.graph.modules["pad"].module().as_any();
    pad.and_then(|any| any.downcast_ref::<DevelopmentModule>())
        .map_or((0, 0), DevelopmentModule::leaving_voices)
}

/// The shrunk pad and the reference, each timed while the dropped voices
/// ring and once they all rest.
fn run() -> [(Duration, Duration); 2] {
    let (mut shrunk, mut sixteen, mut eight) = (struck(16), struck(16), struck(8));
    let built = shrunk.build("pad", VOICED, pad_at(8));
    shrunk
        .live
        .edit(|change| {
            change.upsert_carried("pad", built);
            Ok(())
        })
        .unwrap();
    shrunk.graph.ensure_process_order();
    assert_eq!(leaving(&shrunk).0, 8, "eight voices ring out");
    let ringing = (timed(&mut shrunk, 16), timed(&mut sixteen, 16));
    // Until every dropped voice rests: their notes' 8 s release.
    let mut blocks = 0;
    while leaving(&shrunk).0 > 0 {
        play(&mut shrunk, NOTE_EVERY, 0, NOTE_EVERY);
        blocks += NOTE_EVERY;
        assert!(blocks < 20_000, "the dropped voices rest");
    }
    play(&mut eight, TIMED + blocks, 16, NOTE_EVERY);
    let rested = (timed(&mut shrunk, 0), timed(&mut eight, 0));
    [ringing, rested]
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
}

/// The medians: once every dropped voice rests, within 10% of the pad
/// that never changed.
#[test]
#[ignore = "a bench: run in a release build"]
fn shrink_cost() {
    let _on = RestingScope::enter(true);
    let mut phases = [(Vec::new(), Vec::new()), (Vec::new(), Vec::new())];
    for run_index in 0..2 * RUNS {
        let times = run();
        if run_index >= RUNS {
            for ((shrunk, reference), (s, r)) in phases.iter_mut().zip(times) {
                shrunk.push(s);
                reference.push(r);
            }
        }
    }
    let [ringing, rested] = phases.map(|(s, r)| (median(s), median(r)));
    let per_block = |d: Duration| d / TIMED as u32;
    let ratio = |(s, r): (Duration, Duration)| s.as_secs_f64() / r.as_secs_f64();
    println!(
        "ringing: shrunk {:?}/block, 16 voices {:?}/block, ratio {:.3}",
        per_block(ringing.0),
        per_block(ringing.1),
        ratio(ringing)
    );
    println!(
        "rested: shrunk {:?}/block, 8 voices {:?}/block, ratio {:.3}",
        per_block(rested.0),
        per_block(rested.1),
        ratio(rested)
    );
    assert!(ratio(rested) <= 1.1, "rested {rested:?}");
}
