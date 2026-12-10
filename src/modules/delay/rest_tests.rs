//! A delay rests once its line holds only zeros, tells how far under its
//! own peak its tail is, and once retired is where it would be had its
//! line rung out: a strike after it plays as one into a delay never struck.

use super::tests::{run, RATE};
use super::*;
use crate::modules::note_division::DIVISIONS;
use crate::traits::rest::{Skip, Unbounded};

/// A delay of `max_time` seconds at `time` with `feedback`, its controls
/// settled.
fn delay(max_time: f32, time: f32, feedback: f32) -> Delay {
    let mut delay = Delay::new(RATE, max_time);
    delay.set_control("time", time).unwrap();
    delay.set_control("feedback", feedback).unwrap();
    delay.heads.retarget(delay.time_samples());
    delay.heads.settle();
    delay.feedback.settle();
    delay
}

/// A 5 ms sine burst at 0.05.
fn burst() -> Vec<f32> {
    (0..240).map(|n| 0.05 * (n as f32 * 0.3).sin()).collect()
}

/// `seconds` of silence.
fn silence(seconds: f32) -> Vec<f32> {
    vec![0.0; (seconds * RATE as f32) as usize]
}

#[test]
fn a_silent_delay_rests_and_a_struck_one_holds_a_tail() {
    let mut d = delay(0.5, 0.1, 0.3);
    run(&mut d, &silence(0.01));
    assert_eq!(d.tail(), None, "never struck, its line holds nothing");
    assert_eq!(d.skip(&Unbounded), Skip::Still(1 | 1 << inputs::BPM));
    assert_eq!(d.silent_while(0), Some(1));

    run(&mut d, &burst());
    assert_eq!(d.skip(&Unbounded), Skip::Never, "struck, it sounds");
    let struck = d.tail().expect("struck, its line holds a tail");
    assert!(struck.fed, "the burst fed it");
    assert_eq!(struck.hold, d.line.len() as u64, "it waits out its line");
    assert_eq!(
        struck.cleared, None,
        "what `audio` last carried is still to come"
    );
    run(&mut d, &silence(0.001));
    assert!(
        d.tail().unwrap().cleared.is_some(),
        "nothing moves, so it can be cleared"
    );
    let mut last = 1.0;
    for _ in 0..200 {
        run(&mut d, &silence(0.01));
        let tail = d.tail().unwrap();
        assert!(!tail.fed && tail.level <= 1.0);
        last = tail.level;
    }
    assert!(
        last < 1.0e-4,
        "two seconds on, its repeats are inaudible: {last}"
    );
}

#[test]
fn with_no_feedback_it_rests_once_its_line_has_played_out() {
    let mut d = delay(0.1, 0.05, 0.0);
    run(&mut d, &burst());
    run(&mut d, &silence(0.05));
    assert_eq!(
        d.skip(&Unbounded),
        Skip::Never,
        "its line still holds the burst"
    );
    run(&mut d, &silence(0.2));
    assert_eq!(d.tail(), None);
    assert_eq!(d.skip(&Unbounded), Skip::Still(1 | 1 << inputs::BPM));
}

/// Retired, it is at rest after one block of silence, its heads, feedback
/// and write position as they were, and a strike then plays bit for bit
/// as one into a delay that was never struck.
#[test]
fn a_retired_delay_rests_and_plays_a_strike_as_a_fresh_one() {
    let mut d = delay(0.5, 0.1, 0.3);
    run(&mut d, &burst());
    run(&mut d, &silence(0.3));
    let (time, feedback) = (d.time_samples(), d.feedback.value());
    assert!(d.tail().unwrap().cleared.is_some());
    d.retire();
    assert_eq!(d.tail(), None, "nothing is left in the line");
    assert!(!d.line.is_whole(), "the line refills masked");
    let out = run(&mut d, &silence(0.003));
    assert!(
        out.iter().all(|&x| x == 0.0),
        "the cleared line plays silence"
    );
    assert_eq!(d.skip(&Unbounded), Skip::Still(1 | 1 << inputs::BPM));
    assert_eq!((d.time_samples(), d.feedback.value()), (time, feedback));

    let mut fresh = delay(0.5, 0.1, 0.3);
    run(&mut fresh, &silence(0.003));
    let mut strike = burst();
    strike.extend(silence(1.0));
    let (after, never) = (run(&mut d, &strike), run(&mut fresh, &strike));
    let bits = |out: &[f32]| out.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&after), bits(&never));
    assert!(d.line.is_whole(), "refilled, it plays on the plain path");
}

/// A line far longer than its time still holds the strike after the
/// repeats have fallen away, so its tail must stay quiet for the line's
/// whole length: a later, longer time replays what it still holds.
#[test]
fn a_long_line_waits_its_length_after_the_repeats_fall_away() {
    const BLOCK: f32 = 0.01;
    let mut d = delay(4.0, 0.3, 0.3);
    run(&mut d, &burst());
    let mut quiet_from = None;
    for block in 0..300 {
        run(&mut d, &silence(BLOCK));
        if d.tail().unwrap().level <= 1.0e-4 && quiet_from.is_none() {
            quiet_from = Some(block);
        }
    }
    let quiet_from = quiet_from.expect("its repeats fell away within 3 s");
    let hold = d.tail().unwrap().hold;
    assert_eq!(
        hold,
        d.line.len() as u64,
        "it must stay quiet a line's length"
    );
    let quiet_for = ((300 - quiet_from) as f32 * BLOCK * RATE as f32) as u64;
    assert!(quiet_for < hold, "so it has not retired yet");
    // Raised to 3 s, it plays the strike its line still holds.
    d.set_control("time", 3.0).unwrap();
    let replay = run(&mut d, &silence(0.5))
        .iter()
        .fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(replay > 0.01, "the line still held the strike: {replay}");
}

/// While hold is heard, or fading in or out, the line keeps what it held
/// unrecorded over: its tail counts as at its peak and cannot be cleared.
#[test]
fn a_held_line_never_retires() {
    let mut d = delay(0.5, 0.1, 0.0);
    run(&mut d, &burst());
    run(&mut d, &silence(0.02));
    d.set_control("hold", 1.0).unwrap();
    for _ in 0..300 {
        run(&mut d, &silence(0.01));
        let tail = d.tail().expect("the held line holds the burst");
        assert!(tail.level >= 1.0, "held, it is as loud as its peak");
        assert_eq!(tail.cleared, None, "held, it cannot be cleared");
    }
    d.set_control("hold", 0.0).unwrap();
    run(&mut d, &silence(0.002));
    let tail = d.tail().expect("fading out of hold, the line still sounds");
    assert_eq!(
        tail.cleared, None,
        "fading out of hold, it cannot be cleared"
    );
}

/// A change of time is heard as a crossfade or a slew: while either
/// moves, a clear would change what plays, so none is offered.
#[test]
fn moving_heads_or_feedback_cannot_be_cleared() {
    for glide in [0.0, 1.0] {
        let mut d = delay(0.5, 0.1, 0.3);
        d.set_control("glide", glide).unwrap();
        run(&mut d, &burst());
        d.set_control("time", 0.2).unwrap();
        run(&mut d, &silence(0.003));
        assert_eq!(d.tail().unwrap().cleared, None, "glide {glide}");
    }
    let mut d = delay(0.5, 0.1, 0.3);
    run(&mut d, &burst());
    d.set_control("feedback", 0.1).unwrap();
    run(&mut d, &silence(0.001));
    assert_eq!(d.tail().unwrap().cleared, None, "feedback gliding");
}

/// Feedback at 1 or more could grow a quiet tail back, so even once it
/// settles no clear is offered.
#[test]
fn feedback_that_could_grow_a_tail_back_cannot_be_cleared() {
    let mut d = delay(0.5, 0.1, 0.3);
    run(&mut d, &burst());
    run(&mut d, &silence(0.5));
    assert!(d.tail().unwrap().cleared.is_some());
    d.set_control("feedback", 1.0).unwrap();
    run(&mut d, &silence(0.5));
    assert!(!d.feedback.is_gliding());
    assert_eq!(d.tail().unwrap().cleared, None, "feedback 1");

    // A read that time_mod moves each frame can amplify by 1.25.
    let mut d = delay(0.5, 0.1, 0.85);
    run(&mut d, &burst());
    run(&mut d, &silence(0.01));
    assert!(d.tail().unwrap().cleared.is_some(), "unmodulated, 0.85");
    d.set_input_connected(inputs::TIME_MOD, true);
    run(&mut d, &silence(0.01));
    assert_eq!(d.tail().unwrap().cleared, None, "modulated, 0.85");
}

/// A run plays its first frame's tempo: a patched tempo that moves on a
/// run's last frame has yet to move the heads, so it keeps the delay
/// awake until they have.
#[test]
fn a_tempo_that_moves_on_the_last_frame_keeps_it_awake() {
    let mut d = delay(0.5, 0.1, 0.3);
    let division = DIVISIONS.iter().position(|&d| d == "32nd_note").unwrap();
    d.set_control("division", division as f32).unwrap();
    d.set_input_connected(inputs::BPM, true);
    d.input_block_mut(inputs::BPM).fill(120.0);
    run(&mut d, &silence(0.1));
    assert_eq!(d.skip(&Unbounded), Skip::Still(1 | 1 << inputs::BPM));
    d.input_block_mut(inputs::BPM)[MAX_BLOCK - 1] = 240.0;
    run(&mut d, &silence(MAX_BLOCK as f32 / RATE as f32));
    assert_eq!(d.skip(&Unbounded), Skip::Never, "the new tempo is to come");
    d.input_block_mut(inputs::BPM).fill(240.0);
    run(&mut d, &silence(0.1));
    assert_eq!(d.skip(&Unbounded), Skip::Still(1 | 1 << inputs::BPM));
}

/// Its tail is what it played and wrote since its holder last asked: a
/// loud block is seen even when the holder asks only once after several.
#[test]
fn a_tail_covers_every_block_since_its_holder_last_asked() {
    let mut d = delay(0.5, 0.1, 0.0);
    run(&mut d, &burst());
    assert!(d.tail().is_some());
    // The burst plays back 0.1 s on, in a block of its own; the last of
    // these blocks plays silence.
    let out = run(&mut d, &silence(0.2));
    assert!(out[out.len() - MAX_BLOCK..].iter().all(|&x| x == 0.0));
    assert_eq!(d.tail().unwrap().level, 1.0, "the played burst counts");
}

/// A minute-long line empties in the block that retires it, as a short
/// one does: retiring it zeroes none of its samples.
#[test]
fn a_minute_long_line_retires_in_one_block() {
    let mut d = delay(60.0, 0.3, 0.3);
    run(&mut d, &burst());
    run(&mut d, &silence(0.5));
    d.retire();
    let out = run(&mut d, &silence(0.003));
    assert!(out.iter().all(|&x| x == 0.0));
    assert_eq!(d.skip(&Unbounded), Skip::Still(1 | 1 << inputs::BPM));
    // What it held is still in the buffer, unread: 0.3 s back, the burst.
    d.set_control("time", 0.31).unwrap();
    let replay = run(&mut d, &silence(0.5));
    assert!(replay.iter().all(|&x| x == 0.0), "an emptied line reads 0");
}
