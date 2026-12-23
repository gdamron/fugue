use std::sync::{Arc, Mutex};

use indexmap::IndexMap;

use super::schedule::{parse_schedule_json, SurfaceMap};
use super::*;
use crate::factory::{GraphModule, ModuleFactory};
use crate::modules::cell_sequencer::CellSequencerFactory;
use crate::test_support::levels::Levels;
use crate::{ControlSurface, ControlValue};

/// Builds a scheduler attached to a directory containing a two-channel
/// mixer (id `mixer`, all levels 1.0) and a cell sequencer (id `cells`).
pub(super) fn setup(schedule_json: &str) -> (ControlScheduler, Levels, SurfaceDirectory) {
    let (module, mixer, directory, _cells) = setup_with_cells(schedule_json);
    (module, mixer, directory)
}

/// [`setup`], with the cell sequencer the directory's `cells` controls.
fn setup_with_cells(
    schedule_json: &str,
) -> (ControlScheduler, Levels, SurfaceDirectory, GraphModule) {
    let mixer = Levels::new();
    let config = serde_json::json!({ "cells": [[0], [2]] });
    let built = CellSequencerFactory.build(48_000, &config);
    let built = built.unwrap();
    let mut map: SurfaceMap = IndexMap::new();
    map.insert("mixer".to_string(), mixer.surface());
    map.insert("cells".to_string(), built.control_surface.unwrap());
    let directory: SurfaceDirectory = Arc::new(Mutex::new(map));

    let spec = parse_schedule_json(schedule_json).unwrap();
    let ctrl = ControlSchedulerControls::new(spec);
    ctrl.attach("sched", &directory).unwrap();
    let mut module = ControlScheduler::new(48_000, ctrl);
    module.settle();
    (module, mixer, directory, built.module)
}

/// Sends one gate rising edge (one high frame, then `low_frames` low frames),
/// processing one frame at a time.
pub(super) fn pulse(module: &mut ControlScheduler, low_frames: usize) {
    module.set_input("clock", 1.0).unwrap();
    module.process(1);
    module.set_input("clock", 0.0).unwrap();
    for _ in 0..low_frames {
        module.process(1);
    }
}

#[test]
fn jump_fires_on_exact_step() {
    let (mut module, mixer, _dir) =
        setup(r#"[{ "at_step": 2, "module": "mixer", "control": "level.0", "value": 0.25 }]"#);

    pulse(&mut module, 15); // step 0
    assert_eq!(mixer.level(0), 1.0);
    pulse(&mut module, 15); // step 1
    assert_eq!(mixer.level(0), 1.0);

    // The edge frame that begins step 2 applies the change immediately.
    module.set_input("clock", 1.0).unwrap();
    module.process(1);
    assert_eq!(mixer.level(0), 0.25);
    assert_eq!(module.get_output("step").unwrap(), 2.0);
}

#[test]
fn first_edge_is_step_zero() {
    let (mut module, mixer, _dir) =
        setup(r#"[{ "at_step": 0, "module": "mixer", "control": "level.1", "value": 0.5 }]"#);

    // Nothing fires before any gate arrives.
    for _ in 0..8 {
        module.process(1);
    }
    assert_eq!(mixer.level(1), 1.0);

    module.set_input("clock", 1.0).unwrap();
    module.process(1);
    assert_eq!(mixer.level(1), 0.5);
}

#[test]
fn ramp_hits_exact_boundary_values() {
    let (mut module, mixer, _dir) = setup(
        r#"[{ "at_step": 1, "module": "mixer", "control": "level.0", "value": 0.0, "ramp_steps": 4 }]"#,
    );

    let period = 16;
    pulse(&mut module, period - 1); // step 0
    pulse(&mut module, period - 1); // step 1: ramp starts from 1.0

    // Each subsequent boundary lands exactly on from + (to - from) * k / N.
    for k in 1..=4_u32 {
        module.set_input("clock", 1.0).unwrap();
        module.process(1);
        let expected = 1.0 + (0.0 - 1.0) * (k as f32 / 4.0);
        assert_eq!(
            mixer.level(0),
            expected,
            "boundary {} of the ramp must be exact",
            k
        );
        module.set_input("clock", 0.0).unwrap();
        // Between boundaries the ramp interpolates monotonically without
        // overshooting the next boundary value.
        let next = 1.0 + (0.0 - 1.0) * ((k as f32 + 1.0).min(4.0) / 4.0);
        let mut last = mixer.level(0);
        for _ in 0..period - 1 {
            module.process(1);
            let value = mixer.level(0);
            assert!(value <= last + f32::EPSILON, "ramp must not move backwards");
            assert!(value >= next - f32::EPSILON, "ramp must not overshoot");
            last = value;
        }
    }

    // The ramp is finished: further edges leave the value at its target.
    pulse(&mut module, period - 1);
    assert_eq!(mixer.level(0), 0.0);
}

#[test]
fn jump_cancels_conflicting_ramp() {
    let (mut module, mixer, _dir) = setup(
        r#"[
            { "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.0, "ramp_steps": 8 },
            { "at_step": 2, "module": "mixer", "control": "level.0", "value": 0.7 }
        ]"#,
    );

    pulse(&mut module, 15); // step 0: ramp starts
    pulse(&mut module, 15); // step 1: ramping down
    assert!(mixer.level(0) < 1.0);

    pulse(&mut module, 15); // step 2: jump supersedes the ramp
    assert_eq!(mixer.level(0), 0.7);
    pulse(&mut module, 15); // step 3: cancelled ramp writes nothing further
    assert_eq!(mixer.level(0), 0.7);
}

#[test]
fn reset_rearms_the_schedule() {
    let (mut module, mixer, _dir) =
        setup(r#"[{ "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.5 }]"#);

    pulse(&mut module, 3);
    assert_eq!(mixer.level(0), 0.5);

    mixer.set_level(0, 1.0);
    module.set_input("reset", 1.0).unwrap();
    module.process(1);
    module.set_input("reset", 0.0).unwrap();
    assert_eq!(module.get_output("step").unwrap(), -1.0);

    pulse(&mut module, 3);
    assert_eq!(mixer.level(0), 0.5, "entry re-fires after reset");
}

/// On one sample the reset comes first, and the edge plays step 0.
#[test]
fn a_reset_on_a_clock_edge_plays_step_zero_on_it() {
    let (mut module, mixer, _dir) =
        setup(r#"[{ "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.5 }]"#);
    pulse(&mut module, 3);
    pulse(&mut module, 3);
    mixer.set_level(0, 1.0);

    module.set_input("reset", 1.0).unwrap();
    module.set_input("clock", 1.0).unwrap();
    module.process(1);
    assert_eq!(module.get_output("step").unwrap(), 0.0);
    assert_eq!(mixer.level(0), 0.5);
}

#[test]
fn reset_ends_a_ramp_in_flight() {
    let (mut module, mixer, _dir) = setup(
        r#"[{ "at_step": 1, "module": "mixer", "control": "level.0", "value": 0.0, "ramp_steps": 4 }]"#,
    );
    for _ in 0..3 {
        pulse(&mut module, 15);
    }
    let reached = mixer.level(0);
    assert!(reached > 0.0 && reached < 1.0, "{reached}");

    module.set_input("reset", 1.0).unwrap();
    module.process(1);
    module.set_input("reset", 0.0).unwrap();
    pulse(&mut module, 15); // step 0 again
    assert_eq!(mixer.level(0), reached, "the ramp stops where it was");
}

/// The latest entry on a control holds it, whichever scheduler plays it.
#[test]
fn another_schedulers_entry_ends_a_ramp() {
    let (mut fading, mixer, directory) = setup(
        r#"[{ "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.0, "ramp_steps": 8 }]"#,
    );
    let entry = r#"[{ "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.75 }]"#;
    let controls = ControlSchedulerControls::new(parse_schedule_json(entry).unwrap());
    controls.attach("other", &directory).unwrap();
    let mut other = ControlScheduler::new(48_000, controls);
    other.settle();

    pulse(&mut fading, 15);
    pulse(&mut fading, 15);
    assert!(mixer.level(0) < 1.0);
    pulse(&mut other, 3);
    for _ in 0..3 {
        pulse(&mut fading, 15);
        assert_eq!(mixer.level(0), 0.75);
    }
}

#[test]
fn the_step_is_listed_read_only() {
    let (module, _mixer, _dir) = setup("[]");
    let listed = crate::traits::ControlSurface::controls(module.controls());
    let read_only: Vec<(&str, bool)> = listed
        .iter()
        .map(|meta| (meta.key.as_str(), meta.read_only))
        .collect();
    assert_eq!(read_only, [("schedule", false), ("step", true)]);
}

#[test]
fn schedule_replaced_during_playback_skips_past_entries() {
    let (mut module, mixer, _dir) = setup("[]");
    let ctrl = module.controls().clone();

    pulse(&mut module, 3); // step 0
    pulse(&mut module, 3); // step 1

    ctrl.set_schedule_json(
        r#"[
            { "at_step": 1, "module": "mixer", "control": "level.0", "value": 0.1 },
            { "at_step": 3, "module": "mixer", "control": "level.1", "value": 0.3 }
        ]"#,
    )
    .unwrap();
    module.settle();

    pulse(&mut module, 3); // step 2
    pulse(&mut module, 3); // step 3
    assert_eq!(mixer.level(0), 1.0, "entry in the past must not fire");
    assert_eq!(mixer.level(1), 0.3, "future entry fires at its step");
}

#[test]
fn bool_controls_can_be_scheduled() {
    let (mut module, _mixer, dir, mut cells) = setup_with_cells(
        r#"[{ "at_step": 0, "module": "cells", "control": "wait_for_cycle_end", "value": true }]"#,
    );

    pulse(&mut module, 1);
    crate::control_request::take_automation(cells.module_mut());
    let cells = dir.lock().unwrap().get("cells").unwrap().clone();
    assert_eq!(
        cells.get_control("wait_for_cycle_end").unwrap(),
        crate::ControlValue::Bool(true)
    );
}

/// A trigger is scheduled like any control: the entry fires it once.
#[test]
fn event_controls_can_be_scheduled() {
    let (mut module, _mixer, dir, mut cells) = setup_with_cells(
        r#"[{ "at_step": 0, "module": "cells", "control": "next_cell", "value": 1.0 }]"#,
    );

    pulse(&mut module, 1);
    crate::control_request::take_automation(cells.module_mut());
    cells.module_mut().process(1);
    let surface = dir.lock().unwrap().get("cells").unwrap().clone();
    assert_eq!(
        surface.get_control("cell").unwrap(),
        ControlValue::Number(1.0)
    );
    assert_eq!(
        surface.get_control("next_cell").unwrap(),
        ControlValue::Number(0.0)
    );
}

/// A ramp would fire a trigger on every block it crosses: it is refused.
#[test]
fn an_event_control_cannot_be_ramped() {
    let built = CellSequencerFactory.build(48_000, &serde_json::json!({}));
    let mut map: SurfaceMap = IndexMap::new();
    map.insert("cells".to_string(), built.unwrap().control_surface.unwrap());
    let directory: SurfaceDirectory = Arc::new(Mutex::new(map));
    let schedule = r#"[
        { "at_step": 0, "module": "cells", "control": "next_cell", "value": 1.0, "ramp_steps": 4 }
    ]"#;
    let ctrl = ControlSchedulerControls::new(parse_schedule_json(schedule).unwrap());
    let refused = ctrl.attach("sched", &directory).unwrap_err();
    assert!(refused.contains("cannot be ramped"), "{refused}");
}

#[test]
fn control_targets_reports_unique_modules() {
    let (module, _mixer, _dir) = setup(
        r#"[
            { "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.1 },
            { "at_step": 1, "module": "mixer", "control": "level.1", "value": 0.2 },
            { "at_step": 2, "module": "cells", "control": "wait_for_cycle_end", "value": true }
        ]"#,
    );
    assert_eq!(module.control_targets(), vec!["mixer", "cells"]);
    // A live graph orders modules from the surface, so it must agree.
    assert_eq!(
        module.controls().control_targets(),
        module.control_targets()
    );
}

#[test]
fn attach_resolving_resolves_against_a_pending_directory() {
    let spec = parse_schedule_json(
        r#"[{ "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.5 }]"#,
    )
    .unwrap();
    let ctrl = ControlSchedulerControls::new(spec);
    let directory: SurfaceDirectory = Arc::new(Mutex::new(IndexMap::new()));
    assert!(ctrl.attach("sched", &directory).is_err());

    // The mixer exists only in the directory a pending change will leave.
    let mut pending: SurfaceMap = IndexMap::new();
    pending.insert("mixer".to_string(), Levels::new().surface());
    ctrl.attach_resolving("sched", &directory, &pending)
        .unwrap();
    assert_eq!(ctrl.control_targets(), vec!["mixer"]);
    assert!(directory.lock().unwrap().is_empty());
}

#[test]
fn resolution_rejects_bad_schedules() {
    let cases = [
        (
            r#"[{ "at_step": 0, "module": "nope", "control": "level.0", "value": 0.1 }]"#,
            "unknown module",
        ),
        (
            r#"[{ "at_step": 0, "module": "mixer", "control": "nope", "value": 0.1 }]"#,
            "Unknown control",
        ),
        (
            r#"[{ "at_step": 0, "module": "mixer", "control": "level.0", "value": true }]"#,
            "does not match",
        ),
        (
            r#"[{ "at_step": 0, "module": "sched", "control": "step", "value": 0.0 }]"#,
            "cannot target itself",
        ),
        (
            r#"[{ "at_step": 0, "module": "cells", "control": "cells", "value": 0.1 }]"#,
            "string control",
        ),
    ];
    for (json, needle) in cases {
        let (module, _mixer, _dir) = setup("[]");
        let err = module.controls().set_schedule_json(json).unwrap_err();
        assert!(err.contains(needle), "expected '{}' in '{}'", needle, err);
    }
}

/// Before it is attached a scheduler takes any schedule that parses, and
/// finds its targets as it is attached. Checking a schedule finds them, and
/// refuses the scheduler itself once it knows its own id.
#[test]
fn a_schedule_written_before_it_is_attached_resolves_as_it_is() {
    let to = |module: &str| {
        let entry = r#"[{ "at_step": 0, "module": "ID", "control": "level.0", "value": 0.5 }]"#;
        entry.replace("ID", module)
    };
    let (_, mixer, directory) = setup("[]");
    let surfaces = directory.lock().unwrap().clone();
    let ctrl = ControlSchedulerControls::new(Vec::new());
    let check = |module: &str| {
        let written = ControlValue::from(to(module));
        ctrl.validate_control("schedule", &written, &surfaces)
    };
    check("mixer").unwrap();
    check("nobody").unwrap_err();

    ctrl.set_schedule_json(&to("nobody")).unwrap();
    ctrl.attach("mixer", &directory).unwrap_err();
    ctrl.set_schedule_json(&to("mixer")).unwrap();
    let itself = ctrl.attach("mixer", &directory).unwrap_err();
    ctrl.attach("sched", &directory).unwrap();
    assert_eq!(ctrl.target_module_ids(), ["mixer"]);

    ctrl.name_unattached("mixer");
    check("mixer").expect("it is attached as sched");
    let other = ControlSchedulerControls::new(Vec::new());
    other.name_unattached("mixer");
    let written = ControlValue::from(to("mixer"));
    let refusal = other.validate_control("schedule", &written, &surfaces);
    assert_eq!(refusal.unwrap_err(), itself);

    let mut module = ControlScheduler::new(48_000, ctrl);
    module.settle();
    pulse(&mut module, 3);
    assert_eq!(mixer.level(0), 0.5);
}

#[test]
fn schedule_control_round_trips_as_json() {
    let (module, _mixer, _dir) = setup(
        r#"[{ "at_step": 4, "module": "mixer", "control": "level.0", "value": 0.5, "ramp_steps": 2 }]"#,
    );
    let json = module.controls().schedule_json();
    let reparsed = parse_schedule_json(&json).unwrap();
    assert_eq!(reparsed.len(), 1);
    assert_eq!(reparsed[0].at_step, 4);
    assert_eq!(reparsed[0].ramp_steps, Some(2));
}

#[test]
fn a_bound_scheduler_processes_its_first_block_without_allocating() {
    let schedule = r#"[
        { "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.5 },
        { "at_step": 1, "module": "mixer", "control": "level.1", "value": 0.0, "ramp_steps": 2 }
    ]"#;
    // Bound, the scheduler holds its resolved schedule before it runs.
    let (mut module, mixer, _dir) = setup(schedule);
    let ((), allocs, frees) = crate::alloc_counter::allocator_events(|| {
        pulse(&mut module, 15);
        pulse(&mut module, 15);
    });
    assert_eq!((allocs, frees), (0, 0));
    assert_eq!(mixer.level(0), 0.5);
}

/// One unclamped number, `value`, starting at the lowest `f32`.
const RAW_DECLS: &[crate::control_request::ControlDecl] =
    &[crate::control_request::ControlDecl::new(
        "value",
        crate::control_request::DeclKind::Number {
            min: f32::MIN,
            max: f32::MAX,
        },
        crate::control_request::RtValue::F32(f32::MIN),
        "Unclamped number",
    )];

static RAW: crate::control_request::ControlTable =
    crate::control_request::ControlTable::of(RAW_DECLS);

#[test]
fn ramp_between_extreme_values_writes_only_finite_monotonic_values() {
    use crate::control_request::{ControlCells, RtValue};
    use crate::invention::declared::DeclaredSurface;
    // The overflow repro: the control starts at f32::MIN and ramps to 3.4e38,
    // whose difference overflows f32.
    let cells = Arc::new(ControlCells::new([RtValue::F32(f32::MIN)]));
    let surface: Arc<dyn ControlSurface + Send + Sync> =
        Arc::new(DeclaredSurface::new(RAW.clone(), cells));
    let mut map: SurfaceMap = IndexMap::new();
    map.insert("raw".to_string(), surface.clone());
    let directory: SurfaceDirectory = Arc::new(Mutex::new(map));
    let spec = parse_schedule_json(
        r#"[{ "at_step": 0, "module": "raw", "control": "value", "value": 3.4e38, "ramp_steps": 4 }]"#,
    )
    .unwrap();
    let ctrl = ControlSchedulerControls::new(spec);
    ctrl.attach("sched", &directory).unwrap();
    let mut module = ControlScheduler::new(48_000, ctrl);
    module.settle();

    // Every value the ramp leaves, read after each frame.
    let target = surface.automation("value").unwrap();
    let mut writes = Vec::new();
    for _ in 0..6 {
        module.set_input("clock", 1.0).unwrap();
        module.process(1);
        writes.push(target.current().unwrap());
        module.set_input("clock", 0.0).unwrap();
        for _ in 0..15 {
            module.process(1);
            writes.push(target.current().unwrap());
        }
    }
    writes.dedup();
    assert!(writes.len() > 4, "the ramp must write between boundaries");
    for pair in writes.windows(2) {
        assert!(pair[1] >= pair[0], "ramp moved backwards: {:?}", pair);
    }
    for &value in writes.iter() {
        assert!(value.is_finite(), "ramp wrote a non-finite value");
        assert!((f32::MIN..=3.4e38).contains(&value));
    }
    assert_eq!(*writes.last().unwrap(), 3.4e38_f32);
}

/// A graph recompiling on the audio thread (its fallback after a block
/// size change) asks the scheduler for its targets: while a control thread
/// holds them it gets the targets of the schedule playing, without
/// waiting or taking the lock.
#[test]
fn targets_asked_on_the_audio_thread_never_wait_for_the_control_thread() {
    let (module, _mixer, _dir) =
        setup(r#"[{ "at_step": 0, "module": "mixer", "control": "level.0", "value": 0.5 }]"#);
    assert_eq!(module.control_targets(), ["mixer"]);

    let ctrl = module.ctrl.clone();
    let _held = ctrl.held();
    let _audio = crate::audio_thread::AudioThreadScope::enter();
    assert_eq!(module.control_targets(), ["mixer"]);
}
