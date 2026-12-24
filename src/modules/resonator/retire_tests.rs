//! A resonator says how far under its own peak its tail is, and once it is
//! retired, it is in the state it rests in once every voice has fallen
//! asleep by itself: a strike after it plays as one after that would.

use super::tests::resonator;
use super::*;
use crate::traits::rest::{Skip, Unbounded};

const HOST: usize = 128;

/// A resonator of `model`, struck through `audio` when `audio`, else by
/// its internal exciter.
fn build(model: f32, audio: bool) -> Resonator {
    let mut r = resonator();
    r.set_control("model", model).unwrap();
    r.set_control("damping", 0.3).unwrap();
    r.set_input_connected(AUDIO_IN, audio);
    r
}

/// One host block, struck on its first frame when `strike`.
fn block(r: &mut Resonator, audio: bool, strike: bool) {
    r.inputs[STRUM_IN].fill(0.0);
    r.inputs[AUDIO_IN].fill(0.0);
    if strike {
        if audio {
            for (n, x) in r.inputs[AUDIO_IN].iter_mut().take(48).enumerate() {
                *x = 0.1 * ((n + 1) as f32 * 0.4).sin();
            }
        } else {
            r.inputs[STRUM_IN].fill(1.0);
        }
    }
    r.process(HOST);
}

/// Repeats `done` until it says so, for a minute of host blocks at
/// most.
fn until(mut done: impl FnMut() -> bool) {
    assert!((0..60 * 48_000 / HOST).any(|_| done()), "it never came");
}

#[test]
fn a_struck_resonator_tells_how_far_under_its_peak_it_is() {
    let mut r = build(0.0, true);
    block(&mut r, true, false);
    assert_eq!(r.tail(), None, "never struck, it holds no tail");
    block(&mut r, true, true);
    let struck = r.tail().expect("struck, it holds a tail");
    assert!(struck.fed, "the strike fed it");
    assert!(struck.peak > 0.0);
    assert!(struck.hold >= 2_400, "at least 50 ms: {}", struck.hold);
    let mut last = struck.level;
    for _ in 0..200 {
        block(&mut r, true, false);
        let tail = r.tail().unwrap();
        assert!(!tail.fed);
        assert!(tail.level <= 1.0);
        last = tail.level;
    }
    assert!(last < 1.0e-2, "half a second on it has fallen: {last}");
    let cleared = r
        .tail()
        .unwrap()
        .cleared
        .expect("a modal tail can be cleared");
    assert_eq!(cleared.skip, r_rest_skip_once_asleep());
}

/// How a resonator whose every voice sleeps answers.
fn r_rest_skip_once_asleep() -> Skip {
    let mut r = build(0.0, true);
    block(&mut r, true, false);
    r.skip(&Unbounded)
}

/// Retired, it plays silence and is at rest after one block, its place
/// on the block grid, its glides and its limiter left as they were.
#[test]
fn a_retired_resonator_is_at_rest_with_its_grid_and_limiter_kept() {
    for (model, audio) in [(0.0, true), (0.0, false), (1.0, true)] {
        let mut r = build(model, audio);
        block(&mut r, audio, true);
        block(&mut r, audio, false);
        let (gathered, peak) = (r.gathered, r.limiter.peak());
        r.retire();
        assert_eq!(r.gathered, gathered, "the grid is kept");
        assert_eq!(r.limiter.peak(), peak, "the limiter is kept");
        assert_eq!(r.tail(), None, "it holds no tail");
        block(&mut r, audio, false);
        assert!(
            r.audio[..HOST].iter().all(|&x| x == 0.0),
            "it plays silence"
        );
        assert!(
            matches!(r.skip(&Unbounded), Skip::Exact(_)),
            "model {model}, audio {audio}: at rest"
        );
        assert!(r.silent_while(2).is_some());
    }
}

/// A retired resonator struck again plays what one that fell asleep by
/// itself plays, but for the limiter's release.
#[test]
fn a_strike_after_a_retire_plays_as_after_falling_asleep() {
    for (model, audio) in [(0.0, true), (0.0, false), (1.0, true)] {
        let mut retired = build(model, audio);
        let mut slept = build(model, audio);
        for r in [&mut retired, &mut slept] {
            block(r, audio, true);
        }
        retired.retire();
        // Long enough for the other to fall asleep by itself.
        for _ in 0..(48_000 * 60 / HOST) {
            for r in [&mut retired, &mut slept] {
                block(r, audio, false);
            }
            if !slept.voices.awake() {
                break;
            }
        }
        assert!(!slept.voices.awake(), "it fell asleep by itself");
        let mut most = 0.0f32;
        for strike in [true, false, false, false] {
            block(&mut retired, audio, strike);
            block(&mut slept, audio, strike);
            for (a, b) in retired.audio[..HOST].iter().zip(&slept.audio[..HOST]) {
                most = most.max((a - b).abs());
            }
        }
        assert!(
            most <= 1.0e-6,
            "model {model}, audio {audio}: differs by {most}"
        );
    }
}

/// Struck again 27 ms after its tail retired, while a voice never retired
/// still rings under it, a modal voice plays that voice's strike less its
/// tail: picked up as an awake voice is, not faded in.
#[test]
fn a_strike_soon_after_a_retire_plays_as_on_a_voice_never_retired() {
    for damping in [0.3, 0.6, 0.9] {
        let [mut retired, mut kept, mut tail] = [0; 3].map(|_| build(0.0, true));
        for r in [&mut retired, &mut kept, &mut tail] {
            r.set_control("damping", damping).unwrap();
            block(r, true, true);
        }
        until(|| {
            for r in [&mut retired, &mut kept, &mut tail] {
                block(r, true, false);
            }
            retired.tail().unwrap().level <= 1.0e-4
        });
        retired.retire();
        for _ in 0..10 {
            for r in [&mut retired, &mut kept, &mut tail] {
                block(r, true, false);
            }
        }
        assert!(kept.voices.awake(), "damping {damping}: still ringing");
        let most = strike_again(&mut retired, &mut kept, &mut tail);
        assert!(most <= 1.0e-6, "damping {damping}: differs by {most}");
    }
}

/// Struck after it fell asleep by itself, a modal voice plays as one struck
/// while it still rang, less its tail.
#[test]
fn a_strike_after_falling_asleep_plays_as_on_a_voice_still_ringing() {
    let [mut slept, mut ringing, mut tail] = [0; 3].map(|_| build(0.0, true));
    block(&mut slept, true, true);
    until(|| {
        block(&mut slept, true, false);
        !slept.voices.awake()
    });
    for r in [&mut ringing, &mut tail] {
        block(r, true, true);
        for _ in 0..200 {
            block(r, true, false);
        }
    }
    assert!(ringing.voices.awake());
    let most = strike_again(&mut slept, &mut ringing, &mut tail);
    assert!(most <= 1.0e-6, "differs by {most}");
}

/// Strikes `a` and `b` and plays on for three blocks, `tail` playing what
/// `b` holds unstruck: the largest difference between `a` and `b` less its
/// tail (the voices are linear while the limiter rests, so what is left is
/// rounding: under -120 dBFS; `ModalVoice`'s own test holds it exact).
fn strike_again(a: &mut Resonator, b: &mut Resonator, tail: &mut Resonator) -> f32 {
    let mut most = 0.0f32;
    for strike in [true, false, false, false] {
        block(a, true, strike);
        block(b, true, strike);
        block(tail, true, false);
        for ((x, y), t) in a.audio[..HOST]
            .iter()
            .zip(&b.audio[..HOST])
            .zip(&tail.audio[..HOST])
        {
            most = most.max((x - (y - t)).abs());
        }
    }
    most
}

/// A clear that would change what it plays later is refused: a ringing
/// `string` voice, sympathetic strings struck by the internal exciter, a
/// moving glide, or a strike pending.
#[test]
fn a_tail_that_a_clear_would_change_cannot_be_cleared() {
    let cleared = |r: &Resonator| r.tail().unwrap().cleared.is_some();
    let mut string = build(2.0, true);
    block(&mut string, true, true);
    assert!(!cleared(&string), "a string voice draws noise as it rings");
    let mut halo = build(1.0, false);
    block(&mut halo, false, true);
    block(&mut halo, false, false);
    assert!(!cleared(&halo), "the internal exciter's halo wobbles");
    let mut struck = build(1.0, true);
    block(&mut struck, true, true);
    block(&mut struck, true, false);
    assert!(cleared(&struck), "sympathetic strings struck through audio");
    struck.set_control("position", 0.8).unwrap();
    block(&mut struck, true, false);
    assert!(!cleared(&struck), "a glide moves");
    for _ in 0..10 {
        block(&mut struck, true, false);
    }
    assert!(cleared(&struck), "the glide arrived");
    struck.set_control("model", 2.0).unwrap();
    assert!(
        cleared(&struck),
        "strings struck before keep ringing as they were"
    );
}

/// What its excitation filter still carries after the sound at `audio`
/// stops strikes a voice as much as the sound did: the tail is fed until
/// the filter has emptied.
#[test]
fn a_tail_is_fed_while_its_filter_still_strikes_a_voice() {
    let mut r = build(0.0, true);
    // The darkest filter rings longest after the sound stops.
    r.set_control("brightness", 0.0).unwrap();
    block(&mut r, true, true);
    block(&mut r, true, false);
    assert_eq!(r.inputs[AUDIO_IN][r.last_frame], 0.0);
    assert!(r.tail().unwrap().fed, "the filter still strikes the voice");
    let mut fed = 1;
    while r.tail().is_some_and(|tail| tail.fed) {
        block(&mut r, true, false);
        fed += 1;
        assert!(fed < 48_000 * 10 / HOST, "fed for ten seconds");
    }
    assert!(fed > 1, "fed for {fed} blocks");
}

/// Retired while the modal body rings, a resonator keeps what the strings'
/// input blocker holds, as it does falling asleep by itself, so switching
/// back to the strings plays the same either way.
#[test]
fn a_retire_keeps_what_the_model_in_use_passes_by() {
    let mut retired = build(1.0, true);
    let mut slept = build(1.0, true);
    for r in [&mut retired, &mut slept] {
        block(r, true, true);
        r.set_control("model", 0.0).unwrap();
        r.inputs[AUDIO_IN].fill(0.0);
        r.inputs[AUDIO_IN][0] = 0.1;
        r.process(HOST);
    }
    for _ in 0..(48_000 * 60 / HOST) {
        if !retired.voices.awake() && !slept.voices.awake() {
            break;
        }
        if retired.tail().is_some_and(|tail| tail.cleared.is_some()) {
            retired.retire();
        }
        for r in [&mut retired, &mut slept] {
            block(r, true, false);
        }
    }
    let mut most = 0.0f32;
    for r in [&mut retired, &mut slept] {
        r.set_control("model", 1.0).unwrap();
    }
    for strike in [true, false, false, false] {
        block(&mut retired, true, strike);
        block(&mut slept, true, strike);
        for (a, b) in retired.audio[..HOST].iter().zip(&slept.audio[..HOST]) {
            most = most.max((a - b).abs());
        }
    }
    assert!(most <= 1.0e-6, "differs by {most}");
}

/// Its level raised as it rings, what it plays out rises with it: the
/// tail it holds is measured against what was heard at the strike.
#[test]
fn a_level_raised_as_it_rings_raises_its_tail() {
    let mut r = build(0.0, true);
    r.set_control("level", 0.01).unwrap();
    for _ in 0..20 {
        block(&mut r, true, false);
    }
    block(&mut r, true, true);
    let mut before = r.tail().unwrap().level;
    until(|| {
        block(&mut r, true, false);
        before = r.tail().unwrap().level;
        before <= 1.0e-3
    });
    r.set_control("level", 1.0).unwrap();
    for _ in 0..20 {
        block(&mut r, true, false);
    }
    let after = r.tail().unwrap().level;
    assert!(after > 10.0 * before, "{before} then {after}");
}

/// A sympathetic voice struck through `audio` holds what struck it out of
/// earshot until it comes round its strings' loops, up to a 20 Hz period:
/// its tail must stay quiet at least that long, where a modal body's need
/// only stay quiet for 50 ms.
#[test]
fn a_string_tail_holds_for_as_long_as_its_loop_takes_to_come_round() {
    let mut strings = build(1.0, true);
    block(&mut strings, true, true);
    let longest = strings.voices.longest_pass() as u64;
    assert!(longest > 48_000 / 20, "a 20 Hz period: {longest}");
    assert!(strings.tail().unwrap().hold >= longest);
    let mut modal = build(0.0, true);
    block(&mut modal, true, true);
    assert_eq!(modal.voices.longest_pass(), 0);
    assert_eq!(modal.tail().unwrap().hold, 2_400);
}

/// Struck through `audio` at 220 Hz, retired, then struck at 440 Hz 27 ms
/// later, sympathetic strings play exactly what they play struck at 440 Hz
/// once they fell asleep by themselves (for 40 blocks: longer than the
/// strings' loops take to come round). Against strings never retired, less
/// their own tail, the new note differs a little, as it does after a
/// natural sleep: a still-ringing string glides from its old pitch across
/// the strike's first engine block and rings what it took in then, where a
/// silent one takes the strike at the new pitch. The bound is the measured
/// -88.7 dBFS, with a little margin, against a note peaking at -16.7 dBFS.
#[test]
fn sympathetic_strings_struck_at_a_new_pitch_after_a_retire_play_as_after_sleep() {
    // Retired, never retired, its tail alone, and left to sleep by itself.
    let (soon, kept, tail, slept) = (0, 1, 2, 3);
    let mut rs = [0; 4].map(|_| build(1.0, true));
    for r in &mut rs {
        r.set_control("frequency", 220.0).unwrap();
        block(r, true, true);
    }
    let mut blocks = 1;
    until(|| {
        rs.iter_mut().for_each(|r| block(r, true, false));
        blocks += 1;
        let tail = rs[soon].tail().unwrap();
        tail.level <= 1.0e-4 && tail.cleared.is_some()
    });
    rs[soon].retire();
    assert_eq!(rs[soon].tail(), None, "retired, it rings no more");
    for _ in 0..10 {
        rs.iter_mut().for_each(|r| block(r, true, false));
        blocks += 1;
    }
    assert!(
        rs[kept].voices.awake(),
        "27 ms on, the strings never retired ring"
    );
    let struck_at = blocks;
    for r in [soon, kept] {
        rs[r].set_control("frequency", 440.0).unwrap();
    }
    // Against strings never retired, less their tail, 50 ms on.
    let (mut played, mut difference, mut note) = (Vec::new(), Vec::new(), 0.0f32);
    for n in 0..200 {
        for (r, strike) in [(soon, n == 0), (kept, n == 0), (tail, false)] {
            block(&mut rs[r], true, strike);
        }
        played.extend_from_slice(&rs[soon].audio[..HOST]);
        let both = rs[soon].audio[..HOST].iter().zip(&rs[kept].audio[..HOST]);
        let less = both.zip(&rs[tail].audio[..HOST]);
        difference.extend(less.map(|((x, y), t)| x - (y - t)));
        note = (rs[kept].audio[..HOST].iter()).fold(note, |m, x| m.max(x.abs()));
    }
    let rms = |w: &[f32]| (w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32).sqrt();
    let worst = (difference.windows(2_400).step_by(HOST)).fold(0.0f32, |m, w| m.max(rms(w)));
    assert!(worst > 0.0, "a still-ringing string glides into the strike");
    assert!(
        20.0 * worst.log10() < -85.0,
        "differs by {worst} over 50 ms"
    );
    assert!(
        20.0 * (note / worst).log10() >= 65.0,
        "{worst} against a note peaking at {note}"
    );
    let tenth = 4_800;
    let (start, end) = (
        &difference[..tenth],
        &difference[difference.len() - tenth..],
    );
    assert!(rms(end) < rms(start), "the difference decays with the note");
    // The strings left to sleep by themselves, struck at 440 Hz on the
    // same place of the 24-frame grid: exactly what the retired ones played.
    until(|| {
        block(&mut rs[slept], true, false);
        blocks += 1;
        !rs[slept].voices.awake() && (blocks - struck_at) % 3 == 0
    });
    rs[slept].set_control("frequency", 440.0).unwrap();
    let mut asleep = Vec::new();
    for n in 0..40 {
        block(&mut rs[slept], true, n == 0);
        asleep.extend_from_slice(&rs[slept].audio[..HOST]);
    }
    assert!(asleep.iter().any(|x| x.abs() > 1.0e-3), "the strike sounds");
    assert_eq!(played[..asleep.len()], asleep[..], "as after sleep");
}

#[test]
fn a_reset_plucker_plays_nothing_and_a_cleared_line_holds_nothing() {
    let mut plucker = super::plucker::Plucker::new(48_000, 1);
    plucker.trigger(0.01, 0.2, 0.3);
    let mut out = [0.0f32; 64];
    plucker.process(&mut out);
    assert!(plucker.is_sounding());
    plucker.reset();
    assert!(!plucker.is_sounding());
    let mut out = [0.0f32; 64];
    plucker.process(&mut out);
    assert!(out.iter().all(|&x| x == 0.0));

    let mut line = crate::dsp::DelayLine::new(8);
    for n in 0..8 {
        line.write_and_advance(n as f32 + 1.0);
    }
    line.clear();
    assert!((1..=8).all(|offset| line.read(offset) == 0.0));
}
