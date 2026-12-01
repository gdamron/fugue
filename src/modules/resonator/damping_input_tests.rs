//! The `damping` input: while connected it sets how long the body rings in
//! place of the `damping` control.

use super::tests::resonator;
use super::*;

const RATE: usize = 48_000;
const HOST: usize = 256;

/// Renders `blocks` host blocks, striking at the start of the first, with
/// the `damping` input (when `Some`) reading `damping(frame)`. Returns the
/// mono sum.
fn render(r: &mut Resonator, blocks: usize, damping: Option<&dyn Fn(usize) -> f32>) -> Vec<f32> {
    if damping.is_some() {
        r.set_input_connected(DAMPING_IN, true);
    }
    let mut out = Vec::with_capacity(blocks * HOST);
    for b in 0..blocks {
        r.inputs[STRUM_IN][..HOST].fill(if b == 0 { 1.0 } else { 0.0 });
        if let Some(damping) = damping {
            for (i, x) in r.inputs[DAMPING_IN][..HOST].iter_mut().enumerate() {
                *x = damping(b * HOST + i);
            }
        }
        r.process(HOST);
        out.extend_from_slice(&r.audio[..HOST]);
    }
    out
}

fn with_model(model: usize, damping_control: f32) -> Resonator {
    let mut r = resonator();
    r.set_control("model", model as f32).unwrap();
    r.set_control("damping", damping_control).unwrap();
    r
}

/// A steady signal on the input rings exactly as the control at that value
/// would, whatever the control says, for every model.
#[test]
fn a_steady_input_rings_as_the_control_would() {
    for model in 0..MODELS.len() {
        let blocks = RATE / HOST;
        let by_control = render(&mut with_model(model, 0.5), blocks, None);
        let by_input = render(&mut with_model(model, 0.9), blocks, Some(&|_| 0.5));
        assert_eq!(by_control, by_input, "model {}", MODELS[model]);
    }
}

/// Out-of-range values clamp to 0 to 1, and a value that is not finite
/// reads as the control, sample for sample, with the output finite.
#[test]
fn wild_input_clamps_and_non_finite_reads_as_the_control() {
    let blocks = RATE / 2 / HOST;
    for model in 0..MODELS.len() {
        let name = MODELS[model];
        let cases: [(f32, f32, Option<f32>); 4] = [
            (7.0, 0.5, Some(1.0)),
            (-3.0, 0.5, Some(0.0)),
            (f32::NAN, 0.3, None),
            (f32::INFINITY, 0.3, None),
        ];
        for (wild, control, tame) in cases {
            let got = render(&mut with_model(model, control), blocks, Some(&|_| wild));
            assert!(got.iter().all(|s| s.is_finite()), "{name} at {wild}");
            let want = match tame {
                Some(tame) => render(&mut with_model(model, control), blocks, Some(&|_| tame)),
                None => render(&mut with_model(model, control), blocks, None),
            };
            assert_eq!(got, want, "{name}: {wild} with the control at {control}");
        }
    }
}

/// A string ringing long falls 60 dB within 0.15 s once the input drops
/// to 0, where the control alone would keep it ringing for seconds.
#[test]
fn dropping_the_input_damps_a_ringing_string() {
    let string = MODELS.iter().position(|m| *m == "string").unwrap();
    let drop = RATE / 2;
    let blocks = (drop + RATE / 2) / HOST;
    let x = render(
        &mut with_model(string, 0.8),
        blocks,
        Some(&|frame| if frame < drop { 0.8 } else { 0.0 }),
    );
    let peak = |range: &[f32]| range.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    let before = peak(&x[drop - RATE / 50..drop]);
    let after = peak(&x[drop + RATE * 15 / 100..drop + RATE * 15 / 100 + RATE / 50]);
    assert!(before > 1e-2, "the string rings before the drop: {before}");
    assert!(
        after <= before * 1e-3,
        "60 dB down 0.15 s after the drop: {before} then {after}"
    );
}

/// Unpatching the input hands the ring back to the control, and the
/// port rests at the control's value meanwhile.
#[test]
fn the_unpatched_input_rests_at_the_control() {
    let mut r = with_model(0, 0.7);
    assert_eq!(r.input_rest(DAMPING_IN), Some(0.7));
    assert!(!r.input_fades_in(DAMPING_IN), "damping is not audio");
    render(&mut r, 2, Some(&|_| 0.1));
    r.set_input_connected(DAMPING_IN, false);
    assert_eq!(r.next_patch().damping, 0.7);
}
