//! A reverb rests once its lines and dampers hold only zeros, tells how
//! far under its own peak its tail is, and once retired is where it would
//! be had its tail rung out: a strike after it plays as one into a reverb
//! never struck.

use super::*;
use crate::traits::rest::{Skip, Unbounded};
use crate::MAX_BLOCK;

const RATE: u32 = 48_000;
/// Both inputs, by bit.
const BOTH: u64 = 0b11;

/// A reverb at `room_size` and `decay`, its controls settled.
fn reverb(room_size: f32, decay: f32) -> Reverb {
    let mut reverb = Reverb::new(RATE);
    reverb.set_control("room_size", room_size).unwrap();
    reverb.set_control("decay", decay).unwrap();
    reverb.retuning = Retuning::settled(reverb.tuning(), RATE);
    reverb
}

/// Runs `input` into the left input a block at a time; returns the left
/// output.
fn run(reverb: &mut Reverb, input: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(input.len());
    for chunk in input.chunks(MAX_BLOCK) {
        reverb.input_block_mut(0)[..chunk.len()].copy_from_slice(chunk);
        reverb.process(chunk.len());
        out.extend_from_slice(&reverb.output_block(0)[..chunk.len()]);
    }
    out
}

fn burst() -> Vec<f32> {
    (0..240).map(|n| 0.05 * (n as f32 * 0.3).sin()).collect()
}

fn silence(seconds: f32) -> Vec<f32> {
    vec![0.0; (seconds * RATE as f32) as usize]
}

#[test]
fn a_silent_reverb_rests_and_a_struck_one_holds_a_tail() {
    let mut r = reverb(1.0, 0.087);
    run(&mut r, &silence(0.01));
    assert_eq!(r.tail(), None, "never struck, its lines hold nothing");
    assert_eq!(r.skip(&Unbounded), Skip::Still(BOTH));
    assert_eq!(r.silent_while(0), Some(BOTH));

    run(&mut r, &burst());
    assert_eq!(r.skip(&Unbounded), Skip::Never);
    let struck = r.tail().expect("struck, its lines hold a tail");
    assert!(struck.fed);
    // The longest feedback line at the largest room: about 0.243 s.
    assert!((11_000..13_000).contains(&struck.hold), "{}", struck.hold);
    assert_eq!(
        struck.cleared, None,
        "what an input last carried is still to come"
    );
    run(&mut r, &silence(0.001));
    assert!(r.tail().unwrap().cleared.is_some());
    let mut last = 1.0;
    for _ in 0..250 {
        run(&mut r, &silence(0.01));
        let tail = r.tail().unwrap();
        assert!(!tail.fed && tail.level <= 1.0);
        last = tail.level;
    }
    assert!(
        last < 1.0e-4,
        "2.5 s on, an RT60 under 1.5 s is inaudible: {last}"
    );
}

#[test]
fn a_short_tail_rests_by_itself_once_it_has_flushed() {
    let mut r = reverb(0.0, 0.0);
    run(&mut r, &burst());
    run(&mut r, &silence(4.0));
    assert_eq!(r.tail(), None);
    assert_eq!(r.skip(&Unbounded), Skip::Still(BOTH));
}

/// Retired, it is at rest after one block of silence, and a strike then
/// plays bit for bit as one into a reverb that was never struck.
#[test]
fn a_retired_reverb_rests_and_plays_a_strike_as_a_fresh_one() {
    let mut r = reverb(0.7, 0.087);
    run(&mut r, &burst());
    run(&mut r, &silence(0.5));
    assert!(r.tail().unwrap().cleared.is_some());
    r.retire();
    assert_eq!(r.tail(), None, "nothing is left in its lines");
    assert!(r.emptied, "its lines refill masked");
    let out = run(&mut r, &silence(0.003));
    assert!(
        out.iter().all(|&x| x == 0.0),
        "it plays the silence it holds"
    );
    assert_eq!(r.skip(&Unbounded), Skip::Still(BOTH));

    let mut fresh = reverb(0.7, 0.087);
    run(&mut fresh, &silence(0.003));
    let mut strike = burst();
    strike.extend(silence(1.0));
    let bits = |out: Vec<f32>| out.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(run(&mut r, &strike)), bits(run(&mut fresh, &strike)));
    assert!(!r.emptied, "refilled, it plays on the plain path");
}

/// Frozen, or fading into or out of freeze, it loses nothing: its tail
/// cannot be cleared.
#[test]
fn a_frozen_tail_cannot_be_cleared() {
    let mut r = reverb(0.5, 0.087);
    run(&mut r, &burst());
    r.set_control("freeze", 1.0).unwrap();
    for _ in 0..200 {
        run(&mut r, &silence(0.01));
        assert_eq!(r.tail().unwrap().cleared, None, "frozen");
    }
    assert!(
        r.tail().unwrap().level > 0.01,
        "a frozen tail does not fall"
    );
    r.set_control("freeze", 0.0).unwrap();
    run(&mut r, &silence(0.01));
    assert_eq!(r.tail().unwrap().cleared, None, "fading out of freeze");
}

/// While the room, the decay or the mix moves, a clear would change what
/// plays, so none is offered.
#[test]
fn a_moving_room_or_mix_cannot_be_cleared() {
    for (control, value) in [("room_size", 1.0), ("decay", 0.0), ("wet", 1.0)] {
        let mut r = reverb(0.5, 0.087);
        run(&mut r, &burst());
        run(&mut r, &silence(0.01));
        r.set_control(control, value).unwrap();
        run(&mut r, &silence(0.001));
        assert_eq!(r.tail().unwrap().cleared, None, "{control} moving");
    }
}

/// Behind a closed `wet`, its lines still hold the tail: what it wrote
/// keeps it from counting as quiet.
#[test]
fn a_tail_behind_a_closed_wet_is_still_heard_by_its_lines() {
    let mut r = reverb(0.5, 0.3);
    r.set_control("wet", 0.0).unwrap();
    r.set_control("dry", 0.0).unwrap();
    r.wet.settle();
    r.dry.settle();
    run(&mut r, &burst());
    let out = run(&mut r, &silence(0.5));
    assert!(out.iter().all(|&x| x == 0.0), "it plays nothing");
    assert!(r.tail().unwrap().level > 0.01, "its lines still ring");
}
