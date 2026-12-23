use super::*;

fn controls() -> AgentControls {
    AgentControls::new(true, String::new(), String::new(), "test:echo".into(), 0.0)
}

#[test]
fn telemetry_is_read_only_through_set_control() {
    let controls = controls();
    let surfaces = ControlSurfaceMap::default();
    let telemetry = (controls.controls().into_iter())
        .map(|meta| meta.key)
        .filter(|key| is_telemetry(key));
    for key in telemetry {
        let key = key.as_str();
        let value = match controls.get_control(key).unwrap() {
            ControlValue::Number(_) => ControlValue::Number(7.0),
            _ => ControlValue::String("written".into()),
        };
        let before = controls.get_control(key).unwrap();
        let refusal = format!("Control '{key}' is read-only");
        assert_eq!(
            controls.set_control(key, value.clone()),
            Err(refusal.clone())
        );
        assert_eq!(
            controls.validate_control(key, &value, &surfaces),
            Err(refusal)
        );
        assert_eq!(controls.get_control(key).unwrap(), before, "{key}");
        // The worker's writer still lands it.
        controls.set_telemetry(key, value.clone()).unwrap();
        assert_eq!(controls.get_control(key).unwrap(), value, "{key}");
    }
}

#[test]
fn telemetry_is_listed_read_only() {
    for meta in controls().controls() {
        let key = meta.key.as_str();
        assert_eq!(meta.read_only, controls().refuses_writes(key), "{key}");
    }
}

#[test]
fn trigger_and_reset_are_listed_as_events() {
    for meta in controls().controls() {
        let one_shot = matches!(meta.key.as_str(), "trigger" | "reset");
        assert_eq!(meta.event, one_shot, "{}", meta.key);
    }
}

#[test]
fn telemetry_writer_refuses_parameters() {
    let controls = controls();
    for (key, value) in [
        ("prompt", ControlValue::String("x".into())),
        ("enabled", ControlValue::Bool(false)),
        ("cooldown", ControlValue::Number(3.0)),
    ] {
        let before = controls.get_control(key).unwrap();
        assert!(controls.set_telemetry(key, value).is_err(), "{key}");
        assert_eq!(controls.get_control(key).unwrap(), before, "{key}");
    }
    assert_eq!(
        controls.get_control("prompt").unwrap(),
        String::new().into()
    );
}

#[test]
fn edge_counters_are_internal() {
    let controls = controls();
    controls.increment_trigger();
    controls.increment_trigger();
    controls.increment_reset();
    assert_eq!((controls.trigger_count(), controls.reset_count()), (2, 1));
    // Each edge is claimed once, by whichever handle claims first.
    let other = controls.clone();
    assert!(controls.claim_trigger());
    assert!(!other.claim_trigger());
    assert!(other.claim_reset());
    assert!(!controls.claim_reset());
    controls.increment_trigger();
    assert!(other.claim_trigger());
    assert!(controls.same_instance(&other));
    assert!(!controls.same_instance(&self::controls()));
    for key in ["trigger_count", "reset_count"] {
        assert!(controls.get_control(key).is_err(), "{key}");
        assert!(controls.controls().iter().all(|meta| meta.key != key));
    }
}

#[test]
fn controls_list_in_order() {
    let keys: Vec<String> = controls().controls().into_iter().map(|m| m.key).collect();
    assert_eq!(
        keys,
        [
            "enabled",
            "status",
            "last_error",
            "prompt",
            "system_prompt",
            "backend",
            "last_response",
            "last_parsed_response",
            "history",
            "last_apply_error",
            "request_count",
            "cooldown",
            "trigger",
            "reset",
            "definition",
        ]
    );
}

#[test]
fn parameters_and_events_can_be_scheduled() {
    let controls = controls();
    for key in ["enabled", "cooldown", "trigger", "reset"] {
        assert!(controls.automation(key).is_some(), "{key}");
    }
    // Declared but not automatable: a scheduler refuses it as it loads.
    assert!(controls.declares("request_count"));
    assert!(controls.automation("request_count").is_none());
    // The edges are events: they read idle, holding no state.
    for key in ["trigger", "reset"] {
        assert!(controls.declaration(key).unwrap().decl.event, "{key}");
        assert_eq!(controls.get_control(key), Ok(false.into()), "{key}");
    }
    // The strings are never written from the audio thread: a scheduler
    // refuses string controls as it loads.
    for key in ["prompt", "status", "history"] {
        assert!(!controls.declares(key));
        assert!(matches!(
            controls.get_control(key),
            Ok(ControlValue::String(_))
        ));
    }
}

#[test]
fn writes_before_the_module_runs_are_held_clamped() {
    let controls = controls();
    controls
        .set_control("cooldown", ControlValue::Number(-2.0))
        .unwrap();
    controls
        .set_control("enabled", ControlValue::Bool(false))
        .unwrap();
    assert_eq!(controls.get_control("cooldown"), Ok(0.0.into()));
    assert_eq!(controls.get_control("enabled"), Ok(false.into()));
    assert!(controls
        .set_control("cooldown", ControlValue::Number(f32::NAN))
        .is_err());
}
