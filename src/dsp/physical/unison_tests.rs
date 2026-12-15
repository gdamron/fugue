use std::f32::consts::TAU;

use super::*;
use crate::dsp::physical::stiff_string::tests::peak_near;

const RATE: f32 = 48_000.0;

fn stringing(hz: f32, count: usize, detune: f32) -> Stringing {
    Stringing {
        pitch: TAU * hz / RATE,
        stiffness: 3.3e-4,
        position: 0.12,
        count,
        detune,
        back: 2,
    }
}

fn struck(imbalance: f32) -> Strike {
    Strike {
        felt: Felt {
            mass: 3.0e-3,
            stiffness: 1.1e9,
            exponent: 2.5,
            give: 0.0,
        },
        speed: 2.5,
        impedance: 2.0,
        imbalance,
    }
}

/// What strings at `hz` lose a pass: `own` dB a second each, and `shared`
/// more for what they do together, through the bridge.
fn losses(hz: f32, count: usize, own: f32, shared: f32) -> Losses {
    let per_pass = |db: f32| 10f32.powf(-db / (20.0 * hz));
    Losses {
        gain: [per_pass(own); MAX_STRINGS],
        bright: 0.95,
        coupling: (1.0 - per_pass(shared)) / count as f32,
    }
}

/// The level, in dB, of 20 ms frames of `x`.
fn envelope(x: &[f32]) -> Vec<f32> {
    let n = (RATE * 0.02) as usize;
    x.chunks_exact(n)
        .map(|frame| {
            let power = frame.iter().map(|v| v * v).sum::<f32>() / n as f32;
            10.0 * power.max(1.0e-30).log10()
        })
        .collect()
}

/// Seconds after the peak that `envelope` first falls `db` under it.
fn fall(envelope: &[f32], db: f32) -> f32 {
    let (top, peak) =
        (envelope.iter().enumerate()).fold(
            (0, f32::MIN),
            |best, (i, &v)| if v > best.1 { (i, v) } else { best },
        );
    let after = envelope[top..].iter().position(|&v| v < peak - db).unwrap();
    after as f32 * 0.02
}

fn play(strings: &mut Unison, losses: &Losses, seconds: f32) -> Vec<f32> {
    (0..(seconds * RATE) as usize)
        .map(|_| strings.frame(losses, 1.0, 0).0)
        .collect()
}

#[test]
fn strings_sharing_a_bridge_fall_fast_together_and_slowly_apart() {
    let hz = 261.63;
    let fallen = |count: usize, imbalance: f32, detune: f32| {
        let mut strings = Unison::new(RATE as u32, 2400);
        strings.retune(&stringing(hz, count, detune), 0);
        strings.strike(&struck(imbalance));
        let losses = losses(hz, count, 4.0, 16.0);
        let e = envelope(&play(&mut strings, &losses, 8.0));
        (fall(&e, 20.0), fall(&e, 40.0))
    };
    // One string falls at its whole rate, 20 dB a second.
    let (t20, t40) = fallen(1, 0.0, 0.0);
    assert!((t20 - 1.0).abs() < 0.15 && (t40 - 2.0 * t20).abs() < 0.2);
    // Three struck unevenly and a little apart: the first 20 dB as fast,
    // the next much slower.
    let (t20, t40) = fallen(3, 0.2, 1.0);
    assert!(t20 < 1.3, "{t20}");
    assert!(t40 - t20 > 1.8 * t20, "{t20} then {t40}");
}

#[test]
fn the_bridge_does_not_move_the_pitch_of_strings_in_unison() {
    for count in 1..=MAX_STRINGS {
        let hz = 523.25;
        let mut strings = Unison::new(RATE as u32, 2400);
        strings.retune(&stringing(hz, count, 0.0), 0);
        strings.strike(&struck(0.1));
        let sound = play(&mut strings, &losses(hz, count, 3.0, 12.0), 0.8);
        let got = peak_near(&sound, RATE, hz);
        assert!((1200.0 * (got / hz).log2()).abs() < 1.0, "{count}: {got}");
    }
}

#[test]
fn an_unstruck_string_rings_when_its_bridge_moves_at_its_pitch() {
    let hz = 261.63;
    let level = |drive: f32| {
        let mut strings = Unison::new(RATE as u32, 2400);
        strings.retune(&stringing(hz, 1, 0.0), 0);
        let losses = losses(hz, 1, 3.0, 6.0);
        let step = TAU * drive / RATE;
        let mut late = 0.0f32;
        for n in 0..(RATE as usize) {
            let (x, _) = strings.frame(&losses, 1.0, 0);
            strings.move_bridge(0.001 * (step * n as f32).sin(), 0);
            if n > RATE as usize / 2 {
                late = late.max(x.abs());
            }
        }
        late
    };
    let tuned = level(261.63);
    let off = level(277.18);
    assert!(tuned > 10.0 * off, "{tuned} against {off}");
}

#[test]
fn a_bridge_move_for_a_frame_before_the_strings_were_laid_out_again_is_dropped() {
    let hz = 261.63;
    let mut strings = Unison::new(RATE as u32, 2400);
    strings.retune(&stringing(hz, 2, 0.0), 0);
    let losses = losses(hz, 2, 3.0, 6.0);
    strings.frame(&losses, 1.0, 0);
    strings.frame(&losses, 1.0, 1);
    strings.retune(&stringing(2.0 * hz, 2, 0.0), 2);
    strings.frame(&losses, 1.0, 2);
    strings.move_bridge(0.5, 0);
    strings.move_bridge(0.5, 1);
    assert_eq!(strings.loudest(), 0.0);
    strings.move_bridge(0.5, 2);
    assert_eq!(strings.loudest(), 0.5);
}

#[test]
fn a_note_too_high_for_the_rate_keeps_its_strings_together() {
    // At 16 kHz no loop fits 3,900 Hz: the note plays a semitone or more
    // lower, its strings still a detune apart.
    let rate = 16_000.0;
    let mut strings = Unison::new(16_000, 64);
    let mut high = stringing(3_900.0, 3, 0.5);
    high.pitch = TAU * 3_900.0 / rate;
    high.back = 1;
    strings.retune(&high, 0);
    let pitches = strings.pitches();
    let (low, top) = pitches
        .iter()
        .fold((f32::MAX, 0.0f32), |(l, t), &p| (l.min(p), t.max(p)));
    assert!(top < high.pitch, "it plays lower");
    let cents = 1_200.0 * (top / low).log2();
    assert!((cents - 1.0).abs() < 1.0e-2, "{cents} cents apart");
}
