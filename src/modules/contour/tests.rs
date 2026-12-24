//! Module-level tests: smoothing of control writes, crossfades, and what
//! each input does.

use super::*;
use crate::control_request::apply_declared;
use crate::factory::GraphModule;

const SR: u32 = 48_000;

fn contour(config: serde_json::Value) -> Box<dyn Module> {
    let built = ContourFactory.build(SR, &config).expect("contour builds");
    match built.module {
        GraphModule::Module(module) => module,
        _ => panic!("contour is a plain module"),
    }
}

fn run(module: &mut dyn Module, frames: usize, block: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames);
    let mut left = frames;
    while left > 0 {
        let n = left.min(block);
        module.process(n);
        out.extend_from_slice(&module.output_block(0)[..n]);
        left -= n;
    }
    out
}

fn max_step(x: &[f32]) -> f32 {
    x.windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max)
}

/// A sweep of `shift` writes, one per 64-frame block, glides: the level of
/// a slow envelope output moves smoothly instead of in a staircase.
#[test]
fn a_sweep_of_shift_writes_glides_instead_of_stepping() {
    let mut m = contour(serde_json::json!({
        "output_mode": "envelope", "frequency": 0.01, "shift": 0.0,
    }));
    let warm = run(m.as_mut(), 4800, 64);
    let level = warm.last().copied().unwrap().abs();
    assert!(level > 0.3, "the envelope output carries a level, {level}");
    let mut swept = Vec::new();
    for step in 1..=20 {
        m.set_control("shift", step as f32 / 20.0).unwrap();
        swept.extend(run(m.as_mut(), 64, 64));
    }
    swept.extend(run(m.as_mut(), 960, 64));
    // Each write moves the output by about level / 10; gliding spreads it.
    let worst = max_step(&swept);
    assert!(worst < level * 0.02, "step {worst} at level {level}");
}

/// What outputs 0 to 3 give over `frames`.
fn run_all(module: &mut dyn Module, frames: usize) -> [Vec<f32>; 4] {
    let mut out: [Vec<f32>; 4] = Default::default();
    for _ in 0..frames / 64 {
        module.process(64);
        for (port, heard) in out.iter_mut().enumerate() {
            heard.extend_from_slice(&module.output_block(port)[..64]);
        }
    }
    out
}

/// In `phase`, `shift` spreads the outputs over the cycle: together in the
/// middle, and each lagging or leading the one before by up to a
/// quarter cycle to either side.
#[test]
fn shift_spreads_the_phase_outputs_to_either_side() {
    const CYCLE: isize = 4800;
    for (shift, lag) in [
        (0.5, 0),
        (1.0, CYCLE / 4),
        (0.75, CYCLE / 8),
        (0.25, -CYCLE / 8),
    ] {
        let mut m = contour(serde_json::json!({
            "output_mode": "phase", "frequency": 10.0, "shift": shift,
        }));
        let out = run_all(m.as_mut(), 4 * CYCLE as usize);
        for (heard, j) in out.iter().zip(0..) {
            for n in CYCLE..2 * CYCLE {
                let (this, first) = (heard[n as usize], out[0][(n - j * lag) as usize]);
                assert!(
                    (this - first).abs() < 0.01,
                    "shift {shift} output {j} at {n}"
                );
            }
        }
    }
}

/// `smoothness` rounds the contour off below the middle, and folds it into
/// more turns above.
#[test]
fn smoothness_rounds_below_the_middle_and_folds_above() {
    let measured = |smoothness: f32| {
        let mut m = contour(serde_json::json!({ "frequency": 10.0, "smoothness": smoothness }));
        let out = run(m.as_mut(), 9600, 64).split_off(4800);
        let slopes: Vec<f32> = out.windows(2).map(|w| w[1] - w[0]).collect();
        let bend = slopes
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        let turns = slopes.windows(2).filter(|w| w[0] * w[1] < 0.0).count();
        (bend, turns)
    };
    let (plain, smooth, folded) = (measured(0.5), measured(0.2), measured(1.0));
    assert!(smooth.0 < 0.5 * plain.0, "{smooth:?} {plain:?}");
    assert!(folded.1 > plain.1, "{folded:?} {plain:?}");
}

/// The largest step between samples on any of the outputs.
fn worst_step(outputs: &[Vec<f32>; 4]) -> f32 {
    outputs.iter().map(|out| max_step(out)).fold(0.0, f32::max)
}

/// A change of any choice crossfades: no output steps further than the
/// cycle's own slope, on either side of it, takes it.
#[test]
fn a_change_of_choice_crossfades() {
    for (control, from, position, range) in [
        ("mode", "looping", 0.0, "control"),
        ("mode", "looping", 0.0, "audio"),
        ("range", "control", 1.0, "control"),
        ("range", "audio", 0.0, "control"),
        ("output_mode", "phase", 1.0, "control"),
        ("output_mode", "amplitude", 2.0, "control"),
    ] {
        let mut config = serde_json::json!({ "frequency": 200.0, "shift": 0.9 });
        config["range"] = range.into();
        config[control] = from.into();
        let mut m = contour(config);
        run_all(m.as_mut(), 960);
        let before = worst_step(&run_all(m.as_mut(), 1920));
        let last = m.output_block(0)[63];
        m.set_control(control, position).unwrap();
        let during = run_all(m.as_mut(), 1920);
        let after = worst_step(&run_all(m.as_mut(), 1920));
        let bound = 1.5 * before.max(after);
        let join = (during[0][0] - last).abs();
        let worst = worst_step(&during).max(join);
        assert!(
            worst <= bound,
            "{control} from {from}: {worst} over {bound}"
        );
    }
}

/// A change made during a crossfade waits for it to end, then fades in turn.
#[test]
fn a_change_during_a_crossfade_waits_for_it() {
    // At 100 Hz a crossfade lasts two cycles: 960 samples.
    let (phase, amplitude) = (2.0, 1.0);
    let [mut changed_once, mut changed_twice] = [(); 2].map(|()| {
        let config = serde_json::json!({ "frequency": 100.0, "shift": 0.9 });
        let mut m = contour(config);
        run_all(m.as_mut(), 1920);
        m.set_control("output_mode", amplitude).unwrap();
        run_all(m.as_mut(), 448);
        m
    });
    changed_twice.set_control("output_mode", phase).unwrap();
    let once = run_all(changed_once.as_mut(), 1920);
    let twice = run_all(changed_twice.as_mut(), 1920);
    for (once, twice) in once.iter().zip(&twice) {
        let parted = once.iter().zip(twice).position(|(a, b)| a != b);
        assert!((512..520).contains(&parted.unwrap()), "{parted:?}");
        assert!(max_step(twice) < 1.5 * max_step(&twice[1472..]));
    }
}

/// Renders output 0 with `trigger` fed from `gate(frame)`.
fn run_triggered(module: &mut dyn Module, frames: usize, gate: impl Fn(usize) -> bool) -> Vec<f32> {
    module.set_input_connected(TRIGGER_IN, true);
    let mut out = Vec::with_capacity(frames);
    for start in (0..frames).step_by(64) {
        let block = module.input_block_mut(TRIGGER_IN);
        for (k, slot) in block[..64].iter_mut().enumerate() {
            *slot = f32::from(gate(start + k));
        }
        module.process(64);
        out.extend_from_slice(&module.output_block(0)[..64]);
    }
    out
}

/// A retrigger mid-attack (AD) or a new gate mid-release (AR) carries on
/// from the level the envelope had reached.
#[test]
fn retriggers_carry_on_from_the_current_level() {
    for (mode, gate) in [
        ("ad", (|i| i % 3000 < 10) as fn(usize) -> bool),
        ("ar", |i| {
            i % 30_000 < 12_000 || (19_000..19_500).contains(&(i % 30_000))
        }),
    ] {
        let mut m = contour(serde_json::json!({
            "mode": mode, "output_mode": "envelope", "shift": 1.0, "frequency": 2.0,
        }));
        let out = run_triggered(m.as_mut(), 60_000, gate);
        let peak = out.iter().fold(0.0f32, |p, v| p.max(*v));
        assert!(peak > 0.3, "{mode}: the envelope moves, peak {peak}");
        let worst = max_step(&out);
        assert!(worst < 0.01, "{mode}: step {worst}");
    }
}

/// Runs `m` with input `port` fed from `value(frame)`.
fn run_fed(m: &mut dyn Module, port: usize, frames: usize, value: impl Fn(usize) -> f32) {
    m.set_input_connected(port, true);
    for start in (0..frames).step_by(MAX_BLOCK) {
        for (k, slot) in m.input_block_mut(port)[..MAX_BLOCK].iter_mut().enumerate() {
            *slot = value(start + k);
        }
        m.process(MAX_BLOCK);
    }
}

/// How often the first output of `m` crosses zero upwards in a second.
fn cycles(m: &mut dyn Module) -> usize {
    run(m, SR as usize, 64)
        .windows(2)
        .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
        .count()
}

#[test]
fn the_frequency_input_replaces_the_control_while_connected() {
    let mut m = contour(serde_json::json!({ "frequency": 5.0 }));
    run_fed(m.as_mut(), FREQUENCY_IN, 64, |_| 20.0);
    let fed = cycles(m.as_mut());
    assert!((19..=21).contains(&fed), "{fed} cycles");
    m.set_input_connected(FREQUENCY_IN, false);
    let left = cycles(m.as_mut());
    assert!((4..=6).contains(&left), "{left} cycles");
}

#[test]
fn frequency_mod_adds_hertz_by_its_depth() {
    let config = serde_json::json!({ "frequency": 5.0, "frequency_mod_depth": 10.0 });
    let mut m = contour(config);
    run_fed(m.as_mut(), FREQUENCY_MOD_IN, 64, |_| 1.5);
    let heard = cycles(m.as_mut());
    assert!((19..=21).contains(&heard), "{heard} cycles");
}

#[test]
fn a_clock_sets_the_cycle_until_it_is_disconnected() {
    let mut m = contour(serde_json::json!({ "frequency": 1.0 }));
    let period = 4_800;
    let clock = |i: usize| f32::from(i % period < period / 2);
    m.set_input_connected(CLOCK_IN, true);
    let mut out = Vec::new();
    for start in (0..SR as usize).step_by(64) {
        for (k, slot) in m.input_block_mut(CLOCK_IN)[..64].iter_mut().enumerate() {
            *slot = clock(start + k);
        }
        m.process(64);
        out.extend_from_slice(&m.output_block(0)[..64]);
    }
    let clocked = out[2 * period..].windows(2);
    let clocked = clocked.filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    assert!((7..=9).contains(&clocked), "{clocked} cycles in 8 periods");

    m.set_input_connected(CLOCK_IN, false);
    let left = cycles(m.as_mut());
    assert!(left <= 2, "{left} cycles at 1 Hz");
}

/// The raw envelope over `periods` periods of a 4,800-sample clock, with a
/// trigger at each frame of `triggers` when there are any.
fn clocked_envelope(mode: &str, periods: usize, triggers: &[usize]) -> Vec<f32> {
    let config = serde_json::json!({ "mode": mode, "output_mode": "envelope" });
    let mut m = contour(config);
    m.set_input_connected(CLOCK_IN, true);
    m.set_input_connected(TRIGGER_IN, !triggers.is_empty());
    let mut out = Vec::new();
    for frame in 0..periods * 4_800 {
        m.input_block_mut(CLOCK_IN)[0] = f32::from(frame % 4_800 < 100);
        m.input_block_mut(TRIGGER_IN)[0] = f32::from(triggers.contains(&frame));
        m.process(1);
        out.push(m.output_block(1)[0]);
    }
    out
}

#[test]
fn a_clock_with_no_trigger_starts_an_envelope_on_each_edge() {
    for mode in ["ad", "ar"] {
        let out = clocked_envelope(mode, 6, &[]);
        for edge in (2..6).map(|period| period * 4_800) {
            assert!(out[edge] < 0.05, "{mode}: {} on the edge", out[edge]);
            let middle = out[edge + 2_400];
            assert!(middle > 0.95, "{mode}: {middle} in the middle");
        }
    }
}

#[test]
fn a_clock_with_a_trigger_sets_only_the_envelope_s_length() {
    let start = 3 * 4_800 + 1_000;
    let out = clocked_envelope("ad", 7, &[start]);
    assert!(out[..start].iter().all(|&v| v < 0.001), "it waits");
    assert!(out[start + 2_400] > 0.95, "it peaks half a period in");
    assert!(out[start + 4_700] > 0.01, "it lasts the period");
    assert!(out[start + 4_810..].iter().all(|&v| v < 0.001), "it rests");
}

#[test]
fn an_audio_range_loop_ends_its_attack_and_its_cycle_once_a_cycle() {
    let mut m = contour(serde_json::json!({
        "range": "audio", "output_mode": "envelope", "frequency": 480.0,
    }));
    let (mut last, mut rises) = ([1.0; 2], [const { Vec::new() }; 2]);
    for frame in 0..SR as usize {
        m.process(1);
        for (k, last) in last.iter_mut().enumerate() {
            let gate = m.output_block(2 + k)[0];
            if gate > 0.5 && *last <= 0.5 {
                rises[k].push(frame);
            }
            *last = gate;
        }
    }
    for rises in &rises {
        assert!((479..=480).contains(&rises.len()), "{} gates", rises.len());
        let apart = rises.windows(2).map(|pair| pair[1] - pair[0]);
        assert!(apart.clone().all(|n| (99..=101).contains(&n)));
    }
    let apart = rises[0][100].abs_diff(rises[1][100]);
    assert!((45..=55).contains(&apart), "{apart} samples apart");
}

/// Each modulation input does what moving its control does, scaled by its
/// depth; one that is not a number moves nothing.
#[test]
fn modulation_inputs_move_their_control_by_their_depth() {
    for (key, port) in [
        ("shape", SHAPE_MOD_IN),
        ("slope", SLOPE_MOD_IN),
        ("smoothness", SMOOTHNESS_MOD_IN),
    ] {
        let depth = format!("{key}_mod_depth");
        let render = |control: f32, input: Option<f32>| {
            let config = serde_json::json!({ "frequency": 50.0, key: control, &depth: 0.5 });
            let mut m = contour(config);
            if let Some(value) = input {
                m.set_input_connected(port, true);
                m.input_block_mut(port).fill(value);
            }
            run(m.as_mut(), 4_800, 64)
        };
        let still = render(0.25, None);
        let moved = render(0.75, None);
        assert_ne!(still, moved, "{key}");
        assert_eq!(render(0.25, Some(1.0)), moved, "{key}_mod");
        assert_eq!(render(0.25, Some(f32::NAN)), still, "{key}_mod of NaN");
    }
}

/// In `amplitude`, `shift` moves the contour from the first output to the
/// last on its way up from the middle, where all are silent.
#[test]
fn amplitude_pans_the_contour_across_the_outputs() {
    for (shift, loudest) in [
        (0.5, None),
        (0.6, Some(0)),
        (0.7, Some(1)),
        (0.8, Some(2)),
        (0.9, Some(3)),
        (1.0, Some(3)),
    ] {
        let mut m = contour(serde_json::json!({
            "output_mode": "amplitude", "frequency": 50.0, "shift": shift,
        }));
        let mut peaks = [0.0f32; CHANNELS];
        for _ in 0..150 {
            m.process(64);
            for (channel, peak) in peaks.iter_mut().enumerate() {
                let block = &m.output_block(channel)[..64];
                *peak = block.iter().fold(*peak, |p, v| p.max(v.abs()));
            }
        }
        for (channel, &peak) in peaks.iter().enumerate() {
            let heard = Some(channel) == loudest;
            assert_eq!(peak > 0.5, heard, "shift {shift}: {peaks:?}");
        }
    }
}

#[test]
fn a_choice_the_contour_does_not_have_is_refused() {
    let mut m = contour(serde_json::json!({}));
    for control in [MODE, RANGE, OUTPUT_MODE] {
        let refused = apply_declared(m.as_mut(), control, RtValue::U32(9));
        assert!(refused.is_err(), "{control:?}");
    }
    let config = serde_json::json!({ "mode": "sideways" });
    assert!(ContourFactory.build(SR, &config).is_err());
}

/// An input rests where unpatching it changes nothing; a clock has no such
/// value.
#[test]
fn an_input_at_rest_sounds_as_if_unpatched() {
    let config = serde_json::json!({ "frequency": 300.0, "slope": 0.3 });
    let unpatched = run(contour(config.clone()).as_mut(), 1024, 64);
    for port in (0..INPUTS.len()).filter(|&port| port != CLOCK_IN) {
        let mut m = contour(config.clone());
        let rest = m.input_rest(port).unwrap();
        m.set_input_connected(port, true);
        m.input_block_mut(port).fill(rest);
        assert_eq!(run(m.as_mut(), 1024, 64), unpatched, "{}", INPUTS[port]);
    }
    assert_eq!(contour(config).input_rest(CLOCK_IN), None);
}
