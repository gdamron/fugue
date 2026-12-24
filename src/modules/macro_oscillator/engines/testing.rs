//! What the engines' tests play them with.

use crate::modules::macro_oscillator::engine::{EngineBlock, EngineParameters, ENGINE_BLOCK};

pub const RATE: u32 = 48_000;

/// Defaults at `note`, struck (`trigger`) or left un-triggered.
pub fn params(note: f32, trigger: bool, untriggered: bool) -> EngineParameters {
    EngineParameters {
        note,
        sample_period: 1.0 / RATE as f32,
        harmonics: 0.5,
        harmonics_target: 0.5,
        timbre: 0.5,
        morph: 0.5,
        accent: 0.8,
        trigger,
        untriggered,
        trigger_held: false,
        key: 0,
        scale: 0,
    }
}

/// `blocks` blocks of `render`'s `audio` and `aux`.
pub fn play(
    mut render: impl FnMut(&EngineParameters, &mut EngineBlock, &mut EngineBlock),
    p: &EngineParameters,
    blocks: usize,
) -> (Vec<f32>, Vec<f32>) {
    let (mut out, mut aux) = ([0.0; ENGINE_BLOCK], [0.0; ENGINE_BLOCK]);
    let (mut outs, mut auxes) = (Vec::new(), Vec::new());
    for _ in 0..blocks {
        render(p, &mut out, &mut aux);
        outs.extend_from_slice(&out);
        auxes.extend_from_slice(&aux);
    }
    (outs, auxes)
}

/// One strike at `note`, then `seconds` left to ring.
pub fn strike(
    mut render: impl FnMut(&EngineParameters, &mut EngineBlock, &mut EngineBlock),
    p: EngineParameters,
    seconds: f32,
) -> (Vec<f32>, Vec<f32>) {
    let (mut out, mut aux) = play(&mut render, &EngineParameters { trigger: true, ..p }, 1);
    let blocks = (seconds * RATE as f32) as usize / ENGINE_BLOCK;
    let (o, a) = play(
        &mut render,
        &EngineParameters {
            trigger: false,
            ..p
        },
        blocks,
    );
    out.extend(o);
    aux.extend(a);
    (out, aux)
}

/// Asserts that a drum waits in silence for a strike at `note`, sounds at
/// it, and has rung out by 90 dB four seconds on.
pub fn assert_struck_rings_out(
    mut render: impl FnMut(&EngineParameters, &mut EngineBlock, &mut EngineBlock),
    note: f32,
) {
    let p = params(note, false, false);
    let (out, aux) = play(&mut render, &p, 400);
    assert!(peak(&out) + peak(&aux) < 1e-9);
    let (out, aux) = strike(&mut render, p, 4.0);
    for x in [&out, &aux] {
        assert!(peak(&x[..4_800]) > 0.1, "struck at {}", peak(&x[..4_800]));
        let tail = peak(&x[x.len() - 4_800..]);
        assert!(tail < 10f32.powf(-90.0 / 20.0), "rings at {tail}");
    }
}

/// The loudest sample of `x`.
pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

/// A strike at `note` rendered at `rate` by `engine`, as the loudness
/// (dB RMS, `audio` and `aux`) of 25 ms windows across its first second.
pub fn loudness_over_time<E>(
    rate: u32,
    note: f32,
    new: impl Fn(u32) -> E,
    mut render: impl FnMut(&mut E, &EngineParameters, &mut EngineBlock, &mut EngineBlock),
) -> Vec<(f32, f32)> {
    let mut engine = new(rate);
    let p = EngineParameters {
        sample_period: 1.0 / rate as f32,
        ..params(note, false, false)
    };
    let blocks = rate as usize / ENGINE_BLOCK;
    let mut out = Vec::new();
    let mut aux = Vec::new();
    let (mut o, mut a) = ([0.0; ENGINE_BLOCK], [0.0; ENGINE_BLOCK]);
    for block in 0..blocks {
        let p = EngineParameters {
            trigger: block == 0,
            ..p
        };
        render(&mut engine, &p, &mut o, &mut a);
        out.extend_from_slice(&o);
        aux.extend_from_slice(&a);
    }
    let window = rate as usize / 40;
    let db = |x: &[f32]| 10.0 * (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).log10();
    [0.0f32, 0.05, 0.1, 0.2, 0.4]
        .iter()
        .map(|t| {
            let start = (t * rate as f32) as usize;
            let span = start..start + window;
            (db(&out[span.clone()]), db(&aux[span]))
        })
        .collect()
}

/// Asserts that a drum sounds alike at 44.1 and 96 kHz as at 48 kHz:
/// within 1 dB on average across the windows, and 2 dB in each. The
/// average is the test, since a noisy drum's single 25 ms windows move
/// by most of a decibel with the noise alone; a gain off with the rate
/// moves every window the same way.
pub fn assert_rate_independent(at: impl Fn(u32) -> Vec<(f32, f32)>) {
    let reference = at(48_000);
    for rate in [44_100, 96_000] {
        let got = at(rate);
        let mut drift = (0.0f32, 0.0f32);
        for (window, (got, want)) in got.iter().zip(&reference).enumerate() {
            let delta = (got.0 - want.0, got.1 - want.1);
            assert!(
                delta.0.abs() < 2.0 && delta.1.abs() < 2.0,
                "at {rate} Hz, window {window}: {got:?} against {want:?} at 48 kHz"
            );
            drift = (drift.0 + delta.0, drift.1 + delta.1);
        }
        let n = reference.len() as f32;
        let drift = (drift.0 / n, drift.1 / n);
        assert!(
            drift.0.abs() < 1.0 && drift.1.abs() < 1.0,
            "at {rate} Hz the drum is {drift:?} dB off 48 kHz on average"
        );
    }
}
