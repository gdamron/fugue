//! Re-resolving a schedule for a graph change (see `controls::rebind`).

use std::collections::HashSet;

use super::tests::{pulse, setup};
use super::*;
use crate::test_support::levels::Levels;

const FADE_AT_ONE: &str =
    r#"[{ "at_step": 1, "module": "mixer", "control": "level.0", "value": 0.25 }]"#;

fn touching(id: &str) -> HashSet<String> {
    HashSet::from([id.to_string()])
}

/// `directory`'s surfaces with the mixer rebuilt, and the new mixer.
fn rebuilt(directory: &SurfaceDirectory) -> (Levels, schedule::SurfaceMap) {
    let mixer = Levels::new();
    let mut surfaces = directory.lock().unwrap().clone();
    surfaces.insert("mixer".to_string(), mixer.surface());
    (mixer, surfaces)
}

#[test]
fn a_change_to_a_target_rebinds_the_schedule_to_the_new_one() {
    let (mut module, old, directory) = setup(FADE_AT_ONE);
    let (new, surfaces) = rebuilt(&directory);
    let controls = module.controls().clone();
    let rebound = controls.rebind(None, &touching("mixer"), &surfaces);
    let rebound = rebound.unwrap().expect("its target is rebuilt");
    assert_eq!(rebound.id, "sched");

    let _ = module.apply_payload(SCHEDULE, rebound.payload);
    rebound.written.record();
    pulse(&mut module, 3);
    pulse(&mut module, 3);
    assert_eq!((old.level(0), new.level(0)), (1.0, 0.25));
}

#[test]
fn a_change_to_another_module_leaves_a_settled_schedule_alone() {
    let (module, _mixer, directory) = setup(FADE_AT_ONE);
    let surfaces = directory.lock().unwrap().clone();
    let rebound = module
        .controls()
        .rebind(None, &touching("cells"), &surfaces);
    assert!(rebound.unwrap().is_none());
}

#[test]
fn a_schedule_not_yet_adopted_rebinds_whatever_the_change_touches() {
    let (module, _mixer, directory) = setup("[]");
    let controls = module.controls().clone();
    crate::ControlSurface::set_control(&controls, "schedule", FADE_AT_ONE.into()).unwrap();
    let surfaces = directory.lock().unwrap().clone();
    let rebound = controls.rebind(None, &touching("cells"), &surfaces);
    assert!(rebound.unwrap().is_some());
}

#[test]
fn a_change_that_removes_a_target_is_refused() {
    let (module, _mixer, directory) = setup(FADE_AT_ONE);
    let mut surfaces = directory.lock().unwrap().clone();
    surfaces.shift_remove("mixer");
    let refused = module
        .controls()
        .rebind(None, &touching("mixer"), &surfaces);
    let refused = refused.err().expect("the schedule still names the mixer");
    assert!(refused.contains("mixer"), "{refused}");
}

#[test]
fn a_schedule_written_with_the_change_is_the_one_bound_and_recorded() {
    let (mut module, old, directory) = setup(FADE_AT_ONE);
    let (new, surfaces) = rebuilt(&directory);
    let controls = module.controls().clone();
    let written = r#"[{ "at_step": 0, "module": "mixer", "control": "level.1", "value": 0.5 }]"#;
    let rebound = controls.rebind(Some(written), &touching("mixer"), &surfaces);
    let rebound = rebound.unwrap().unwrap();
    let _ = module.apply_payload(SCHEDULE, rebound.payload);
    rebound.written.record();
    pulse(&mut module, 3);
    pulse(&mut module, 3);
    assert_eq!((new.level(0), new.level(1)), (1.0, 0.5));
    assert_eq!((old.level(0), old.level(1)), (1.0, 1.0));

    let shown = crate::ControlSurface::get_control(&controls, "schedule").unwrap();
    let shown = schedule::parse_schedule_json(shown.as_string().unwrap()).unwrap();
    assert_eq!(shown, schedule::parse_schedule_json(written).unwrap());
}
