use std::f32::consts::TAU;

use super::*;

/// A lone string struck by an impulse at `position`, its bridge rigid,
/// played for `seconds`: what arrives at the bridge.
pub(crate) fn ring(rate: f32, hz: f32, b: f32, position: f32, seconds: f32) -> Vec<f32> {
    let pitch = TAU * hz / rate;
    let back = 2;
    let stretch = Stretch::design(pitch, b, Tuning::room(pitch, position, back));
    let tuning = Tuning::of(pitch, stretch, position, back).expect("the loop fits");
    let mut string = StiffString::new((rate / 20.0) as usize);
    string.retune(&tuning, stretch);
    // About 3 dB a second.
    let gain = 10f32.powf(-3.0 / (20.0 * hz));
    let frames = (seconds * rate) as usize;
    let mut out = Vec::with_capacity(frames);
    for n in 0..frames {
        let x = string.arrive(gain, 1.0);
        let (from_nut, from_bridge) = string.at_hammer();
        let push = if n == 0 { 1.0 } else { 0.0 };
        string.send(from_nut + push, from_bridge + push, -x);
        out.push(x);
    }
    out
}

/// The frequency near `guess` (within 60 cents) where `signal`'s windowed
/// spectrum peaks, in Hz.
pub(crate) fn peak_near(signal: &[f32], rate: f32, guess: f32) -> f32 {
    let n = signal.len();
    let window: Vec<f64> = (0..n)
        .map(|i| {
            let w = (std::f64::consts::PI * i as f64 / n as f64).sin();
            w * w * signal[i] as f64
        })
        .collect();
    let magnitude = |hz: f64| {
        let step = std::f64::consts::TAU * hz / rate as f64;
        let (mut re, mut im) = (0.0, 0.0);
        let (s, c) = step.sin_cos();
        let (mut sn, mut cn) = (0.0f64, 1.0f64);
        for x in &window {
            re += x * cn;
            im -= x * sn;
            (sn, cn) = (sn * c + cn * s, cn * c - sn * s);
        }
        re * re + im * im
    };
    let (mut lo, mut hi) = (
        guess as f64 * 2f64.powf(-60.0 / 1200.0),
        guess as f64 * 2f64.powf(60.0 / 1200.0),
    );
    // A coarse scan first, then golden sections around the best.
    let steps = 24;
    let mut best = lo;
    let mut best_value = -1.0;
    for i in 0..=steps {
        let hz = lo + (hi - lo) * i as f64 / steps as f64;
        let value = magnitude(hz);
        if value > best_value {
            (best, best_value) = (hz, value);
        }
    }
    let span = (hi - lo) / steps as f64;
    (lo, hi) = (best - span, best + span);
    let golden = 0.618_033_988_75;
    for _ in 0..30 {
        let a = hi - golden * (hi - lo);
        let b = lo + golden * (hi - lo);
        if magnitude(a) > magnitude(b) {
            hi = b;
        } else {
            lo = a;
        }
    }
    (0.5 * (lo + hi)) as f32
}

fn cents(a: f32, b: f32) -> f32 {
    1200.0 * (a / b).log2()
}

/// A piano's stiffness coefficient near `hz`, from C2 to C4.
fn piano(hz: f32) -> f32 {
    let key = 69.0 + 12.0 * (hz / 440.0).log2();
    3.3e-4 * 3f32.powf((key - 60.0) / 12.0) + 3.5e-5 * 2f32.powf((30.0 - key) / 4.5)
}

#[test]
fn the_fundamental_is_in_tune_however_stiff_the_string_and_wherever_it_is_struck() {
    for rate in [44_100.0, 96_000.0] {
        for hz in [41.2, 261.63, 2093.0] {
            for b in [0.0, piano(hz), 0.03] {
                for position in [0.02, 0.12, 0.5] {
                    let out = ring(rate, hz, b, position, 0.6);
                    let got = peak_near(&out, rate, hz);
                    assert!(
                        cents(got, hz).abs() < 1.0,
                        "{hz} Hz at {rate}, B {b}, struck at {position}: {got} Hz"
                    );
                }
            }
        }
    }
}

#[test]
fn a_stiff_string_runs_its_partials_sharp_like_a_piano_string() {
    let rate = 48_000.0;
    for hz in [65.41, 261.63] {
        let b = piano(hz);
        let out = ring(rate, hz, b, 0.13, 1.0);
        let f1 = peak_near(&out, rate, hz);
        let mut last = 0.0;
        for k in 2..=8 {
            let want = cents(stiff_partial(k as f32, b), k as f32);
            let got = cents(
                peak_near(&out, rate, hz * stiff_partial(k as f32, b)),
                f1 * k as f32,
            );
            assert!(
                (got - want).abs() < 2.0 + 0.25 * want,
                "{hz} Hz partial {k}: {got:+.1} cents, a stiff string {want:+.1}"
            );
            assert!(
                got >= last - 0.5,
                "{hz} Hz partial {k} below the one before"
            );
            last = got;
        }
    }
}

#[test]
fn an_ideal_string_keeps_its_partials_whole() {
    let rate = 48_000.0;
    for hz in [65.41, 261.63] {
        let out = ring(rate, hz, 0.0, 0.13, 1.0);
        let f1 = peak_near(&out, rate, hz);
        for k in 2..=8 {
            let got = cents(peak_near(&out, rate, hz * k as f32), f1 * k as f32);
            assert!(got.abs() < 1.0, "{hz} Hz partial {k}: {got:+.2} cents");
        }
    }
}

#[test]
fn a_bar_stretches_its_second_partial_well_past_an_octave() {
    let rate = 44_100.0;
    let out = ring(rate, 261.63, 0.03, 0.12, 1.0);
    let f1 = peak_near(&out, rate, 261.63);
    let f2 = peak_near(&out, rate, 261.63 * stiff_partial(2.0, 0.03));
    assert!(f2 / f1 >= 2.08, "second partial at {} times", f2 / f1);
}

#[test]
fn the_design_leaves_the_loop_room_to_tune_at_the_top() {
    // C8 at 44.1 kHz, as stiff as a bar, struck at the middle: the chain
    // gets what fits and the lines still tune.
    let rate = 44_100.0;
    let pitch = TAU * 4200.0 / rate;
    let room = Tuning::room(pitch, 0.5, 2);
    let stretch = Stretch::design(pitch, 1.0, room);
    assert!(stretch.lag(pitch) / pitch <= room.max(0.0) + 1.0e-3);
    let tuning = Tuning::of(pitch, stretch, 0.5, 2).expect("the loop fits");
    assert!(tuning.back >= 2 && tuning.out >= 1 && tuning.nut >= 1);
}

#[test]
fn whatever_is_fed_in_the_string_stays_finite() {
    let mut string = StiffString::new(2400);
    let pitch = TAU * 440.0 / 48_000.0;
    let stretch = Stretch::design(pitch, 0.5, Tuning::room(pitch, 0.1, 2));
    string.retune(&Tuning::of(pitch, stretch, 0.1, 2).unwrap(), stretch);
    for n in 0..10_000 {
        let x = string.arrive(1.0, 1.0);
        let (a, b) = string.at_hammer();
        let wild = if n % 3 == 0 { f32::INFINITY } else { 1.0e30 };
        string.send(a + wild, b - wild, -x + f32::NAN);
        assert!(x.is_finite() && x.abs() <= 4.0 * BOUND);
    }
}
