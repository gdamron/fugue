//! An unpatched input glides to rest over ten milliseconds rather than
//! stepping there, whichever way the edit unpatches it.

use serde_json::{json, Value};

use super::{Release, Releases, MAX_RELEASES};
use crate::invention::graph::ramps::test_support::{
    assert_ramps, engine, largest_step, render, still, RAMP,
};
use crate::RenderEngine;

/// A still square wave (a constant 1 for the first seconds) through vca
/// `voice`, whose `level` is patched from vca `cv` holding a still square at
/// 0.25: the dac plays 0.25 until the patch goes, then `voice`'s own level,
/// 1. A block of 128 frames.
fn patched() -> RenderEngine {
    patched_with(json!([]), json!([]))
}

/// [`patched`], with `modules` and `connections` added.
fn patched_with(modules: Value, connections: Value) -> RenderEngine {
    let mut all = json!([
        still("a"), still("b"),
        { "id": "cv", "type": "vca", "config": { "level": 0.25 } },
        { "id": "voice", "type": "vca" }
    ]);
    let mut cables = json!([
        { "from": "a", "from_port": "audio", "to": "cv", "to_port": "audio" },
        { "from": "cv", "from_port": "audio", "to": "voice", "to_port": "level" },
        { "from": "b", "from_port": "audio", "to": "voice", "to_port": "audio" },
        { "from": "voice", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]);
    for (list, more) in [(&mut all, modules), (&mut cables, connections)] {
        let more = more.as_array().unwrap().iter().cloned();
        list.as_array_mut().unwrap().extend(more);
    }
    engine(all, cables)
}

/// `out` glides from 0.25 to 1 in even steps over the release, and stays.
fn assert_glides_to_rest(out: &[f32]) {
    assert_ramps(0.25, 1.0, out);
}

#[test]
fn a_disconnected_input_glides_to_where_it_rests() {
    let mut engine = patched();
    assert!(render(&mut engine, 1_024).iter().all(|&x| x == 0.25));
    engine.disconnect("cv", "audio", "voice", "level").unwrap();
    assert_glides_to_rest(&render(&mut engine, 2_048));
}

#[test]
fn removing_the_module_feeding_an_input_releases_it_too() {
    let mut engine = patched();
    render(&mut engine, 1_024);
    engine.remove_module("cv").unwrap();
    assert_glides_to_rest(&render(&mut engine, 2_048));
}

#[test]
fn an_input_patched_again_as_it_releases_is_the_connections_again() {
    let mut engine = patched();
    render(&mut engine, 1_024);
    engine.disconnect("cv", "audio", "voice", "level").unwrap();
    let released = render(&mut engine, 128);
    assert!(released[127] > 0.25);
    engine.connect("cv", "audio", "voice", "level").unwrap();
    let out = render(&mut engine, 2_048);
    assert!(out.iter().all(|&x| x == 0.25), "{:?}", &out[..4]);
}

#[test]
fn an_unpatched_audio_input_fades_rather_than_cuts() {
    let mut engine = patched();
    render(&mut engine, 1_024);
    engine.disconnect("voice", "audio", "dac", "audio").unwrap();
    let out = render(&mut engine, 2_048);
    assert!(largest_step(0.25, &out) <= 0.25 / RAMP as f32 * 1.01);
    assert!(out[RAMP - 1..].iter().all(|&x| x == 0.0));
}

#[test]
fn a_control_written_as_its_input_releases_moves_where_it_rests() {
    let mut engine = patched();
    render(&mut engine, 1_024);
    engine.disconnect("cv", "audio", "voice", "level").unwrap();
    let mut out = render(&mut engine, 128);
    engine
        .perform_control("voice", "level", crate::ControlValue::Number(0.5))
        .unwrap();
    out.extend(render(&mut engine, 2_048));
    let even = 0.75 / RAMP as f32;
    assert!(largest_step(0.25, &out) <= even * 1.01);
    for (i, &x) in out.iter().enumerate().skip(128 + RAMP) {
        assert!(
            (x - 0.5).abs() < 1e-6,
            "frame {i}: {x}, not at the level written"
        );
    }
}

#[test]
fn a_release_follows_its_module_when_a_later_edit_moves_it() {
    let mut engine = patched();
    render(&mut engine, 1_024);
    engine.disconnect("cv", "audio", "voice", "level").unwrap();
    let mut out = render(&mut engine, 128);
    // The first module goes: `voice` moves down the order mid-release.
    engine.remove_module("a").unwrap();
    out.extend(render(&mut engine, 2_048));
    assert_glides_to_rest(&out);
}

#[test]
fn an_input_in_a_feedback_loop_glides_to_rest_too() {
    // `voice` feeds `b` back through a silent vca: the loop runs a sample
    // at a time.
    let mut engine = patched_with(
        json!([{ "id": "fb", "type": "vca", "config": { "level": 0.0 } }]),
        json!([
            { "from": "voice", "from_port": "audio", "to": "fb", "to_port": "audio" },
            { "from": "fb", "from_port": "audio", "to": "b", "to_port": "frequency_mod" }
        ]),
    );
    // The loop's first frame waits on its feedback; from then on, steady.
    let steady = render(&mut engine, 1_024);
    assert!(steady[1..].iter().all(|&x| x == 0.25), "{:?}", &steady[..4]);
    engine.disconnect("cv", "audio", "voice", "level").unwrap();
    assert_glides_to_rest(&render(&mut engine, 2_048));
}

/// [`patched`] with a second cable into `voice`'s `level`, from vca `cv2`
/// holding the still square at 0.5: the dac plays the sum, 0.75.
fn summed() -> RenderEngine {
    patched_with(
        json!([{ "id": "cv2", "type": "vca", "config": { "level": 0.5 } }]),
        json!([
            { "from": "a", "from_port": "audio", "to": "cv2", "to_port": "audio" },
            { "from": "cv2", "from_port": "audio", "to": "voice", "to_port": "level" }
        ]),
    )
}

#[test]
fn a_cable_removed_from_a_summed_input_glides_out() {
    let mut engine = summed();
    assert!(render(&mut engine, 1_024).iter().all(|&x| x == 0.75));
    engine.disconnect("cv2", "audio", "voice", "level").unwrap();
    assert_ramps(0.75, 0.25, &render(&mut engine, 2_048));
}

#[test]
fn removing_one_module_of_a_fan_in_glides_its_cable_out() {
    let mut engine = summed();
    render(&mut engine, 1_024);
    engine.remove_module("cv2").unwrap();
    assert_ramps(0.75, 0.25, &render(&mut engine, 2_048));
}

#[test]
fn a_cable_gliding_out_carries_on_through_another_edit() {
    let mut engine = summed();
    render(&mut engine, 1_024);
    engine.disconnect("cv2", "audio", "voice", "level").unwrap();
    let mut out = render(&mut engine, 128);
    // An edit elsewhere, `voice` connected before and after.
    engine.disconnect("a", "audio", "cv2", "audio").unwrap();
    out.extend(render(&mut engine, 2_048));
    assert_ramps(0.75, 0.25, &out);
}

#[test]
fn the_last_cable_unpatched_as_another_glides_out_releases_from_both() {
    let mut engine = summed();
    render(&mut engine, 1_024);
    engine.disconnect("cv2", "audio", "voice", "level").unwrap();
    let mut out = render(&mut engine, 128);
    engine.disconnect("cv", "audio", "voice", "level").unwrap();
    out.extend(render(&mut engine, 2_048));
    // Down a quarter of the way to 0.25, then on to rest at 1 without a
    // step: neither glide's own step is more than 0.75 over the release.
    assert!(largest_step(0.75, &out) <= 0.75 / RAMP as f32 * 1.01);
    for (i, &x) in out.iter().enumerate().skip(128 + RAMP - 1) {
        assert!((x - 1.0).abs() < 1e-6, "frame {i}: {x}, not at rest");
    }
}

#[test]
fn a_cable_patched_back_as_it_glides_out_is_the_routes_again() {
    let mut engine = summed();
    render(&mut engine, 1_024);
    engine.disconnect("cv2", "audio", "voice", "level").unwrap();
    let released = render(&mut engine, 128);
    assert!(released[127] < 0.75);
    engine.connect("cv2", "audio", "voice", "level").unwrap();
    let out = render(&mut engine, 2_048);
    assert!(out.iter().all(|&x| x == 0.75), "{:?}", &out[..4]);
}

/// [`summed`] with `cv2` and an idle oscillator `z` ahead of every other
/// module, so removing either moves the rest down the order.
fn summed_up_front() -> RenderEngine {
    engine(
        json!([
            still("z"),
            { "id": "cv2", "type": "vca", "config": { "level": 0.5 } },
            still("a"), still("b"),
            { "id": "cv", "type": "vca", "config": { "level": 0.25 } },
            { "id": "voice", "type": "vca" }
        ]),
        json!([
            { "from": "a", "from_port": "audio", "to": "cv", "to_port": "audio" },
            { "from": "a", "from_port": "audio", "to": "cv2", "to_port": "audio" },
            { "from": "cv", "from_port": "audio", "to": "voice", "to_port": "level" },
            { "from": "cv2", "from_port": "audio", "to": "voice", "to_port": "level" },
            { "from": "b", "from_port": "audio", "to": "voice", "to_port": "audio" },
            { "from": "voice", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]),
    )
}

#[test]
fn a_fan_in_glides_out_its_cable_when_the_edit_moves_the_rest() {
    let mut engine = summed_up_front();
    assert!(render(&mut engine, 1_024).iter().all(|&x| x == 0.75));
    engine.remove_module("cv2").unwrap();
    assert_ramps(0.75, 0.25, &render(&mut engine, 2_048));
}

#[test]
fn a_cable_patched_back_after_an_edit_moves_it_is_the_routes_again() {
    let mut engine = summed_up_front();
    render(&mut engine, 1_024);
    engine.disconnect("cv2", "audio", "voice", "level").unwrap();
    render(&mut engine, 128);
    // `cv2` and `voice` move down the order as the share glides.
    engine.remove_module("z").unwrap();
    engine.connect("cv2", "audio", "voice", "level").unwrap();
    let out = render(&mut engine, 2_048);
    assert!(out.iter().all(|&x| x == 0.75), "{:?}", &out[..4]);
}

#[test]
fn a_cable_removed_from_an_input_in_a_feedback_loop_glides_out_too() {
    let mut engine = patched_with(
        json!([
            { "id": "cv2", "type": "vca", "config": { "level": 0.5 } },
            { "id": "fb", "type": "vca", "config": { "level": 0.0 } }
        ]),
        json!([
            { "from": "a", "from_port": "audio", "to": "cv2", "to_port": "audio" },
            { "from": "cv2", "from_port": "audio", "to": "voice", "to_port": "level" },
            { "from": "voice", "from_port": "audio", "to": "fb", "to_port": "audio" },
            { "from": "fb", "from_port": "audio", "to": "b", "to_port": "frequency_mod" }
        ]),
    );
    let steady = render(&mut engine, 1_024);
    assert!(steady[1..].iter().all(|&x| x == 0.75), "{:?}", &steady[..4]);
    engine.disconnect("cv2", "audio", "voice", "level").unwrap();
    assert_ramps(0.75, 0.25, &render(&mut engine, 2_048));
}

#[test]
fn inputs_unpatched_past_the_slots_go_to_rest_at_once() {
    // Seventy voices, each playing a hundredth of a still 1 at the level
    // `cv` holds, 0.25, or its own once unpatched, 1.
    const VOICES: usize = 70;
    let mut modules = vec![
        still("a"),
        json!({ "id": "cv", "type": "vca", "config": { "level": 0.25 } }),
        json!({ "id": "quiet", "type": "vca", "config": { "level": 0.01 } }),
    ];
    let mut cables = vec![
        json!({ "from": "a", "from_port": "audio", "to": "cv", "to_port": "audio" }),
        json!({ "from": "a", "from_port": "audio", "to": "quiet", "to_port": "audio" }),
    ];
    for i in 0..VOICES {
        let id = format!("v{i}");
        modules.push(json!({ "id": id, "type": "vca" }));
        cables.extend([
            json!({ "from": "quiet", "from_port": "audio", "to": id, "to_port": "audio" }),
            json!({ "from": "cv", "from_port": "audio", "to": id, "to_port": "level" }),
            json!({ "from": id, "from_port": "audio", "to": "dac", "to_port": "audio" }),
        ]);
    }
    let mut engine = engine(Value::Array(modules), Value::Array(cables));
    let before = *render(&mut engine, 1_024).last().unwrap();
    assert!((before - 0.175).abs() < 1e-4, "{before}");

    engine.remove_module("cv").unwrap();
    let out = render(&mut engine, 2_048);
    let stepped = (VOICES - MAX_RELEASES) as f32 * 0.01 * 0.75;
    let even = MAX_RELEASES as f32 * 0.01 * 0.75 / RAMP as f32;
    assert!(
        (out[0] - (before + stepped + even)).abs() < 1e-4,
        "{}",
        out[0]
    );
    assert!(largest_step(out[0], &out) <= even * 1.01);
    assert!((out[RAMP] - 0.7).abs() < 1e-4, "{}", out[RAMP]);
}

#[test]
fn nothing_glides_from_or_to_a_value_that_is_not_a_number() {
    let mut releases = Releases::default();
    for (from, to) in [(f32::NAN, 0.0), (f32::INFINITY, 0.0), (0.0, f32::NAN)] {
        let release = Release {
            from,
            to,
            ..Release::default()
        };
        assert!(!releases.begin(release));
    }
    assert!(releases.is_empty());
}
