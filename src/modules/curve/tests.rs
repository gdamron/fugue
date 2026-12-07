use serde_json::{json, Value};

use super::*;
use crate::factory::GraphModule;
use crate::ModuleRegistry;

/// A module built as the registry builds it, so the factory's reading of
/// the config is under test, not a copy of it.
fn build(config: Value) -> Result<GraphModule, String> {
    let built = ModuleRegistry::default()
        .build(TYPE_ID, 48_000, &config)
        .map_err(|error| error.to_string())?;
    assert!(built.control_surface.is_none(), "a curve has no controls");
    Ok(built.module)
}

/// The output for each of `inputs`, run in blocks as the graph does.
fn run(curve: &mut dyn Module, inputs: &[f32]) -> Vec<f32> {
    let mut out = Vec::new();
    for chunk in inputs.chunks(MAX_BLOCK) {
        curve.input_block_mut(0)[..chunk.len()].copy_from_slice(chunk);
        assert!(curve.process(chunk.len()));
        out.extend_from_slice(&curve.output_block(0)[..chunk.len()]);
    }
    out
}

fn map(config: Value, inputs: &[f32]) -> Vec<f32> {
    run(build(config).unwrap().module_mut(), inputs)
}

#[test]
fn a_bare_config_builds_the_input_unchanged() {
    let out = map(json!({}), &[-2.0, 0.0, 0.25, 0.5, 1.0, 3.0]);
    // Past the ends the line holds its end values, 0 and 1.
    assert_eq!(out, [0.0, 0.0, 0.25, 0.5, 1.0, 1.0]);
}

#[test]
fn the_output_follows_the_line_and_holds_the_end_values() {
    let out = map(
        json!({ "points": [[0, 0], [1, 10]] }),
        &[0.25, -3.0, 7.0, 0.0, 1.0],
    );
    assert!((out[0] - 2.5).abs() < 1e-6);
    assert_eq!(out[1..], [0.0, 10.0, 0.0, 10.0]);
}

#[test]
fn several_points_bend_the_line_and_every_segment_is_reached_from_any_other() {
    let points = [
        [0.0, 0.0],
        [0.5, 1.0],
        [0.75, 0.25],
        [2.0, 0.25],
        [3.0, -1.0],
    ];
    let reference = |x: f64| {
        if x <= points[0][0] {
            return points[0][1];
        }
        for pair in points.windows(2) {
            if x < pair[1][0] {
                let t = (x - pair[0][0]) / (pair[1][0] - pair[0][0]);
                return pair[0][1] + t * (pair[1][1] - pair[0][1]);
            }
        }
        points[points.len() - 1][1]
    };
    // Up, down, and jumping across the segments.
    let mut inputs: Vec<f32> = (-20..=80).map(|n| n as f32 * 0.05).collect();
    inputs.extend((-20..=80).rev().map(|n| n as f32 * 0.05));
    inputs.extend([2.9, 0.1, 1.5, 0.6, 2.5, 0.0, 3.0, 0.76, -1.0]);
    let out = map(json!({ "points": points }), &inputs);
    for (x, y) in inputs.iter().zip(&out) {
        assert!(
            (f64::from(*y) - reference(f64::from(*x))).abs() < 1e-5,
            "{x}: {y}"
        );
    }
}

#[test]
fn two_points_can_invert_audio_sample_by_sample() {
    let sine: Vec<f32> = (0..4800)
        .map(|n| (std::f32::consts::TAU * 440.0 * n as f32 / 48_000.0).sin())
        .collect();
    let out = map(json!({ "points": [[-1, 1], [1, -1]] }), &sine);
    for (x, y) in sine.iter().zip(&out) {
        assert!((x + y).abs() < 1e-6, "{x} became {y}");
    }
}

#[test]
fn pitch_reads_frequencies_as_note_numbers_with_a_straight_line_per_semitone() {
    let config = json!({ "axis": "pitch", "points": [[36, 1], [60, 0.5], [84, 0]] });
    let out = map(
        config.clone(),
        &[261.63, 130.81, 65.41, 523.25, 1046.5, 20.0, 5000.0],
    );
    let expected = [0.5, 0.75, 1.0, 0.25, 0.0, 1.0, 0.0];
    for (y, want) in out.iter().zip(expected) {
        assert!((y - want).abs() < 0.001, "{y} vs {want}");
    }
    // A quarter tone above middle C sits a quarter of a semitone along.
    let quarter = 440.0 * 2f64.powf((60.5 - 69.0) / 12.0);
    let y = map(config, &[quarter as f32])[0];
    assert!((y - (0.5 - 0.5 / 24.0 * 0.5)).abs() < 1e-4, "{y}");
}

#[test]
fn an_input_that_is_not_a_frequency_gives_the_first_points_value() {
    let linear = json!({ "points": [[0, 3], [1, 4]] });
    let pitch = json!({ "axis": "pitch", "points": [[20, 3], [90, 4]] });
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    assert_eq!(map(linear, &bad), [3.0; 3]);
    let bad = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.0,
        -0.0,
        -440.0,
        1e-40,
    ];
    assert_eq!(map(pitch, &bad), [3.0; 7]);
}

#[test]
fn the_output_is_always_finite() {
    // A rise that overflows partway along must not reach a sink.
    let wide = json!({ "points": [[-1, -3.0e38], [1, 3.0e38]] });
    let inputs = [-2.0, -0.999, 0.0, 0.999, 2.0, f32::NAN, f32::INFINITY];
    assert!(map(wide, &inputs).iter().all(|y| y.is_finite()));
}

#[test]
fn a_config_that_cannot_work_is_refused_naming_the_module_and_the_key() {
    let many: Vec<[usize; 2]> = (0..33).map(|n| [n, n]).collect();
    let cases = [
        (json!({ "points": [[0, 0]] }), "'points'"),
        (json!({ "points": [] }), "'points'"),
        (json!({ "points": many }), "'points'"),
        (json!({ "points": "0,0 1,1" }), "'points'"),
        (json!({ "points": [[0, 0], [1]] }), "'points[1]'"),
        (json!({ "points": [[0, 0], [1, 1, 2]] }), "'points[1]'"),
        (json!({ "points": [[0, 0], 1] }), "'points[1]'"),
        (json!({ "points": [[0, 0], [1, "high"]] }), "'points[1][1]'"),
        (json!({ "points": [[0, 0], [1e39, 1]] }), "'points[1][0]'"),
        (json!({ "points": [[0, 0], [1, 1e39]] }), "'points[1][1]'"),
        (
            json!({ "points": [[0, 0], [1, 1], [1, 2]] }),
            "'points[2][0]'",
        ),
        (
            json!({ "points": [[0, 0], [1, 1], [0.5, 2]] }),
            "'points[2][0]'",
        ),
        (
            json!({ "points": [[0, -3.0e38], [1e-30, 3.0e38]] }),
            "'points[1]'",
        ),
        // A run too wide to subtract, flat or not.
        (
            json!({ "points": [[-3.0e38, 0], [3.0e38, 0]] }),
            "'points[1]'",
        ),
        (
            json!({ "points": [[-3.0e38, 0], [3.0e38, 1]] }),
            "'points[1]'",
        ),
        (json!({ "axis": "log" }), "'axis'"),
        (json!({ "axis": 3 }), "'axis'"),
        (json!({ "axis": "Pitch" }), "'axis'"),
    ];
    for (config, key) in cases {
        let error = build(config.clone())
            .err()
            .unwrap_or_else(|| panic!("{config} built"));
        assert!(
            error.starts_with("curve config ") && error.contains(key),
            "{config}: {error}"
        );
    }
    let error = ModuleRegistry::default().build(TYPE_ID, 48_000, &json!({ "shape": 1 }));
    let error = error.err().unwrap().to_string();
    assert!(
        error.contains("curve") && error.contains("'shape'"),
        "{error}"
    );
}

#[test]
fn an_absent_or_null_key_takes_its_default() {
    let out = map(json!({ "points": null, "axis": null }), &[0.5]);
    assert_eq!(out, [0.5]);
}

#[test]
fn points_may_be_written_as_whole_numbers_or_floats_and_be_far_from_the_origin() {
    let out = map(
        json!({ "points": [[-1000, 2], [1000.0, 4]] }),
        &[0.0, -1000.0, 500.0],
    );
    assert!((out[0] - 3.0).abs() < 1e-5);
    assert_eq!((out[1], out[2]), (2.0, 3.5));
}

#[test]
fn ports_are_named_value_and_an_unknown_port_is_refused() {
    let mut built = build(json!({})).unwrap();
    let curve = built.module_mut();
    assert_eq!(
        (curve.inputs(), curve.outputs()),
        (&["value"][..], &["value"][..])
    );
    curve.set_input("value", 0.5).unwrap();
    curve.process(1);
    assert_eq!(curve.get_output("value"), Ok(0.5));
    assert!(curve.set_input("audio", 1.0).is_err());
    assert!(curve.get_output("audio").is_err());
}
