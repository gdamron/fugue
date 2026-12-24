use super::*;
use serde_json::json;

const RATE: u32 = 1000;

fn envelope(controls: [f32; 4]) -> Adsr {
    let mut adsr = Adsr::new(RATE);
    for (key, value) in ["attack", "decay", "sustain", "release"]
        .iter()
        .zip(controls)
    {
        adsr.set_control(key, value).unwrap();
    }
    adsr
}

/// Renders `frames` with the gate held at `gate`, a frame at a time.
fn render(adsr: &mut dyn Module, gate: f32, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|_| {
            adsr.input_block_mut(GATE_IN)[0] = gate;
            adsr.process(1);
            adsr.output_block(0)[0]
        })
        .collect()
}

fn assert_near(played: &[f32], expected: &[f32]) {
    assert_eq!(played.len(), expected.len());
    for (i, (x, y)) in played.iter().zip(expected).enumerate() {
        assert!((x - y).abs() < 1e-5, "frame {i}: {x} is not {y}");
    }
}

#[test]
fn it_stays_at_zero_until_the_gate_rises() {
    assert_eq!(render(&mut Adsr::new(RATE), 0.0, 4), [0.0; 4]);
}

#[test]
fn each_stage_lasts_the_time_it_is_given() {
    let mut adsr = envelope([0.004, 0.005, 0.5, 0.004]);
    let held = render(&mut adsr, 1.0, 9);
    assert_near(&held, &[0.25, 0.5, 0.75, 1.0, 0.8, 0.6, 0.5, 0.5, 0.5]);
    let released = render(&mut adsr, 0.0, 4);
    assert_near(&released, &[0.25, 0.0, 0.0, 0.0]);
    assert_eq!(released[1..], [0.0; 3], "ends at exactly zero");
}

#[test]
fn a_stage_of_no_time_ends_at_once() {
    let mut adsr = envelope([0.0, 0.0, 0.5, 0.0]);
    assert_eq!(render(&mut adsr, 1.0, 3), [1.0, 0.5, 0.5]);
    assert_eq!(render(&mut adsr, 0.0, 1), [0.0]);
}

#[test]
fn a_gate_that_moves_mid_stage_carries_on_from_the_level() {
    let mut adsr = envelope([0.01, 0.01, 0.5, 0.02]);
    assert_near(&render(&mut adsr, 1.0, 4), &[0.1, 0.2, 0.3, 0.4]);
    // Up again mid-release: the attack starts from where the release was.
    assert_near(&render(&mut adsr, 0.0, 2), &[0.35, 0.3]);
    assert_near(&render(&mut adsr, 1.0, 2), &[0.4, 0.5]);
}

#[test]
fn a_time_changed_mid_stage_keeps_the_level_and_changes_the_rate() {
    let mut adsr = envelope([0.01, 0.0, 1.0, 0.01]);
    assert_near(&render(&mut adsr, 1.0, 2), &[0.1, 0.2]);
    adsr.set_control("attack", 0.005).unwrap();
    assert_near(&render(&mut adsr, 1.0, 5), &[0.4, 0.6, 0.8, 1.0, 1.0]);

    assert_near(&render(&mut adsr, 0.0, 2), &[0.9, 0.8]);
    adsr.set_control("release", 0.005).unwrap();
    assert_near(&render(&mut adsr, 0.0, 2), &[0.6, 0.4]);
}

#[test]
fn a_patched_input_stands_in_for_its_control_on_every_frame() {
    let mut adsr = envelope([1.0, 1.0, 0.0, 1.0]);
    adsr.input_block_mut(GATE_IN)[..9].copy_from_slice(&[1., 1., 1., 1., 1., 1., 1., 0., 0.]);
    let patched: [(usize, &[f32]); 4] = [
        (ATTACK_IN, &[0.01, 0.01, 0.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0]),
        (DECAY_IN, &[9.0, 9.0, 9.0, 0.01, 0.005, 0.0, 9.0, 9.0, 9.0]),
        // Held within 0 to 1.
        (SUSTAIN_IN, &[0.2, 0.2, 0.2, 0.2, 0.2, 0.6, 3.0, 0.2, 0.2]),
        (RELEASE_IN, &[9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 0.01, -1.0]),
    ];
    for (port, values) in patched {
        adsr.set_input_connected(port, true);
        adsr.input_block_mut(port)[..9].copy_from_slice(values);
    }
    adsr.process(9);
    let expected = [0.1, 0.2, 1.0, 0.9, 0.7, 0.6, 1.0, 0.9, 0.0];
    assert_near(&adsr.output_block(0)[..9], &expected);
}

#[test]
fn a_sustain_that_is_no_number_leaves_the_envelope_in_range() {
    let mut adsr = envelope([0.0, 0.002, 0.5, 0.0]);
    adsr.set_input("sustain", f32::NAN).unwrap();
    assert_near(&render(&mut adsr, 1.0, 5), &[1.0, 0.5, 0.0, 0.0, 0.0]);
}

#[test]
fn an_unpatched_input_gives_way_to_its_control() {
    let mut adsr = envelope([0.01, 0.0, 1.0, 0.0]);
    adsr.set_input("attack", 0.005).unwrap();
    assert_near(&render(&mut adsr, 1.0, 2), &[0.2, 0.4]);
    adsr.set_input_connected(ATTACK_IN, false);
    assert_near(&render(&mut adsr, 1.0, 2), &[0.5, 0.6]);
}

#[test]
fn unknown_ports_are_refused() {
    let mut adsr = Adsr::new(RATE);
    assert!(adsr.set_input("invalid", 0.5).is_err());
    assert!(adsr.get_output("invalid").is_err());
}

#[test]
fn controls_are_held_to_their_ranges() {
    let mut adsr = Adsr::new(RATE);
    adsr.set_control("attack", -1.0).unwrap();
    adsr.set_control("sustain", 2.0).unwrap();
    assert_eq!(adsr.get_control("attack").unwrap(), 0.0);
    assert_eq!(adsr.get_control("sustain").unwrap(), 1.0);
    assert!(adsr.set_control("attack", f32::NAN).is_err());
}

#[test]
fn the_factory_builds_the_configured_envelope() {
    let config = json!({ "attack": 0.002, "decay": 0.0, "sustain": 0.25, "release": 0.001 });
    let mut built = AdsrFactory.build(RATE, &config).unwrap();
    let adsr = built.module.module_mut();
    assert_near(&render(adsr, 1.0, 4), &[0.5, 1.0, 0.25, 0.25]);
    assert_near(&render(adsr, 0.0, 1), &[0.0]);
    assert!(AdsrFactory
        .build(RATE, &json!({ "attack": "slow" }))
        .is_err());
}
