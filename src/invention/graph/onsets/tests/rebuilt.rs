//! A module an edit rebuilds keeps its id, but its cables into inputs that
//! fade in come in as new ones: the old instance's last value glides out
//! beneath the new one ramping in.

use serde_json::{json, Value};

use super::{edit, MAX_ONSETS};
use crate::invention::graph::ramps::test_support::{
    assert_ramps, engine, largest_step, near, render, still, RAMP,
};
use crate::RenderEngine;

/// Curve `shape`, scaling `a`, a still 1, to `level`.
fn shaper(id: &str, level: f32) -> Value {
    json!({ "id": id, "type": "curve", "config": { "points": points(level) } })
}

fn points(level: f32) -> Value {
    json!([[-1.0, -level], [1.0, level]])
}

/// `a` through curve `shape` at `level`, with `extra` modules and
/// connections.
fn shaped(level: f32, extra: Value, connections: Value) -> RenderEngine {
    let mut modules = vec![still("a"), shaper("shape", level)];
    modules.extend(extra.as_array().unwrap().iter().cloned());
    let mut cables =
        vec![json!({ "from": "a", "from_port": "audio", "to": "shape", "to_port": "value" })];
    cables.extend(connections.as_array().unwrap().iter().cloned());
    engine(Value::Array(modules), Value::Array(cables))
}

/// Rebuilds `shape` at `level`, as a reload of its points does.
fn rebuild(engine: &RenderEngine, level: f32) {
    edit(engine, json!([swap(level)]));
}

fn swap(level: f32) -> Value {
    json!({ "op": "swap_module", "id": "shape", "module_type": "curve",
            "config": { "points": points(level) } })
}

fn into_dac() -> Value {
    json!([{ "from": "shape", "from_port": "value", "to": "dac", "to_port": "audio" }])
}

#[test]
fn a_rebuilt_source_crossfades_as_a_cable_swapped_by_hand() {
    let mut rebuilt = shaped(1.0, json!([]), into_dac());
    assert!(render(&mut rebuilt, 1_024).iter().all(|&x| near(x, 1.0)));
    rebuild(&rebuilt, 0.5);
    let out = render(&mut rebuilt, 2_048);
    assert_ramps(1.0, 0.5, &out);

    // The same change made by hand: `other`, `a` at half, swapped in.
    let mut by_hand = shaped(
        1.0,
        json!([shaper("other", 0.5)]),
        json!([
            { "from": "a", "from_port": "audio", "to": "other", "to_port": "value" },
            { "from": "shape", "from_port": "value", "to": "dac", "to_port": "audio" }
        ]),
    );
    render(&mut by_hand, 1_024);
    edit(
        &by_hand,
        json!([
            { "op": "disconnect", "from": "shape", "from_port": "value", "to": "dac", "to_port": "audio" },
            { "op": "connect", "from": "other", "from_port": "value", "to": "dac", "to_port": "audio" }
        ]),
    );
    let reference = render(&mut by_hand, 2_048);
    for (i, (x, y)) in out.iter().zip(&reference).enumerate() {
        assert!((x - y).abs() < 1e-6, "frame {i}: {x} against {y}");
    }
}

#[test]
fn a_rebuilt_source_into_an_input_that_does_not_fade_steps() {
    let mut engine = shaped(
        1.0,
        json!([still("b"), { "id": "voice", "type": "vca" }]),
        json!([
            { "from": "b", "from_port": "audio", "to": "voice", "to_port": "audio" },
            { "from": "shape", "from_port": "value", "to": "voice", "to_port": "level" },
            { "from": "voice", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]),
    );
    assert!(render(&mut engine, 1_024).iter().all(|&x| near(x, 1.0)));
    rebuild(&engine, 0.5);
    let out = render(&mut engine, 1_024);
    assert!(out.iter().all(|&x| near(x, 0.5)), "{:?}", &out[..4]);
}

/// `shape` at 0.5 beside `quiet`, `b` at 0.25, into the dac: 0.75 in
/// all. `shape` also feeds `mute`, a vca at 0, into the dac, so it plays
/// on, ahead of the dac, once unpatched from it.
fn beside_quiet() -> RenderEngine {
    let mut engine = shaped(
        0.5,
        json!([still("b"),
               { "id": "quiet", "type": "vca", "config": { "level": 0.25 } },
               { "id": "mute", "type": "vca", "config": { "level": 0.0 } }]),
        json!([
            { "from": "b", "from_port": "audio", "to": "quiet", "to_port": "audio" },
            { "from": "shape", "from_port": "value", "to": "dac", "to_port": "audio" },
            { "from": "quiet", "from_port": "audio", "to": "dac", "to_port": "audio" },
            { "from": "shape", "from_port": "value", "to": "mute", "to_port": "audio" },
            { "from": "mute", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]),
    );
    assert!(render(&mut engine, 1_024).iter().all(|&x| near(x, 0.75)));
    engine
}

fn unpatch_shape() -> Value {
    json!({ "op": "disconnect", "from": "shape", "from_port": "value", "to": "dac", "to_port": "audio" })
}

#[test]
fn a_cable_unpatched_from_a_rebuilt_source_glides_out_from_its_old_value() {
    let mut engine = beside_quiet();
    edit(&engine, json!([swap(0.25), unpatch_shape()]));
    // Falling with the new instance playing would step to 0.5 at once.
    assert_ramps(0.75, 0.25, &render(&mut engine, 2_048));
}

#[test]
fn a_falling_cable_whose_source_is_then_rebuilt_glides_out_from_its_old_value() {
    // Rebuilt before a block plays, and as the cable falls.
    for played in [0, 128] {
        let mut engine = beside_quiet();
        edit(&engine, json!([unpatch_shape()]));
        let mut out = if played > 0 {
            render(&mut engine, played)
        } else {
            Vec::new()
        };
        rebuild(&engine, 0.25);
        out.extend(render(&mut engine, 2_048));
        let largest = largest_step(0.75, &out);
        assert!(largest <= 0.5 / RAMP as f32 * 1.01, "{played}: {largest}");
        assert!(
            out[played + RAMP..].iter().all(|&x| near(x, 0.25)),
            "{played}"
        );
    }
}

#[test]
fn a_source_rebuilt_as_it_ramps_in_glides_from_what_was_heard() {
    let mut engine = shaped(1.0, json!([]), json!([]));
    render(&mut engine, 1_024);
    engine.connect("shape", "value", "dac", "audio").unwrap();
    let mut out = render(&mut engine, 256);
    let heard = out[255];
    rebuild(&engine, 0.5);
    out.extend(render(&mut engine, 2_048));
    // Rising at 1/480 a frame, then moving to 0.5 from about 0.53.
    assert!(largest_step(0.0, &out) <= 1.01 / RAMP as f32, "{heard}");
    assert!(out[256 + RAMP..].iter().all(|&x| near(x, 0.5)));
}

#[test]
fn a_source_rebuilt_twice_before_a_block_glides_from_the_first() {
    let mut engine = shaped(1.0, json!([]), into_dac());
    render(&mut engine, 1_024);
    rebuild(&engine, 0.5);
    rebuild(&engine, 0.25);
    assert_ramps(1.0, 0.25, &render(&mut engine, 2_048));
}

#[test]
fn a_cable_made_twice_from_a_rebuilt_source_crossfades_each() {
    let twice = json!([
        { "from": "shape", "from_port": "value", "to": "dac", "to_port": "audio" },
        { "from": "shape", "from_port": "value", "to": "dac", "to_port": "audio" }
    ]);
    let mut engine = shaped(0.25, json!([]), twice);
    assert!(render(&mut engine, 1_024).iter().all(|&x| near(x, 0.5)));
    rebuild(&engine, 0.125);
    assert_ramps(0.5, 0.25, &render(&mut engine, 2_048));
}

#[test]
fn a_rebuilt_source_with_more_cables_than_slots_steps_the_rest_to_what_it_now_plays() {
    // `shape` into seventy vcas, each a hundredth of what the dac plays.
    const CABLES: usize = 70;
    let ids: Vec<String> = (0..CABLES).map(|i| format!("v{i}")).collect();
    let vca = |id: &String| json!({ "id": id, "type": "vca", "config": { "level": 0.01 } });
    let cables = ids.iter().flat_map(|id| {
        [
            json!({ "from": "shape", "from_port": "value", "to": id, "to_port": "audio" }),
            json!({ "from": id, "from_port": "audio", "to": "dac", "to_port": "audio" }),
        ]
    });
    let mut engine = shaped(1.0, ids.iter().map(vca).collect(), cables.collect());
    let before = *render(&mut engine, 1_024).last().unwrap();
    assert!((before - 0.7).abs() < 1e-4, "{before}");

    rebuild(&engine, 0.5);
    let out = render(&mut engine, 2_048);
    // Sixty-four crossfade; six play the new instance whole, with nothing
    // of the old one beneath.
    let stepped = (CABLES - MAX_ONSETS) as f32 * 0.01 * 0.5;
    let even = MAX_ONSETS as f32 * 0.01 * 0.5 / RAMP as f32;
    assert!(
        (out[0] - (before - stepped - even)).abs() < 1e-4,
        "{}",
        out[0]
    );
    assert!(largest_step(out[0], &out) <= even * 1.01);
    assert!((out[RAMP] - 0.35).abs() < 1e-4, "{}", out[RAMP]);
}
