//! Integration tests for the graph command queue (runtime mutation).

use fugue::{ControlValue, GraphCommandError, Invention, RunningInvention};

#[path = "support/pump.rs"]
mod pump;
#[path = "support/signal.rs"]
mod signal;

use pump::{Pump, BLOCK, RATE};
use signal::peak;

fn build_simple_invention() -> (RunningInvention, Pump) {
    let json = r#"
    {
        "name": "Command Test",
        "modules": [
            {
                "id": "osc",
                "type": "oscillator",
                "config": {"frequency": 440.0}
            },
            {
                "id": "dac",
                "type": "dac"
            }
        ],
        "connections": [
            {"from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio"}
        ]
    }
    "#;

    let invention: Invention = serde_json::from_str(json).expect("Failed to parse invention");
    pump::play(invention)
}

/// The ids of the running modules, in order.
fn modules(running: &RunningInvention) -> Vec<String> {
    let snapshot = running.full_snapshot();
    snapshot.modules.into_iter().map(|m| m.info.id).collect()
}

/// The running cables, as (from, to, to port).
fn cables(running: &RunningInvention) -> Vec<(String, String, String)> {
    let snapshot = running.full_snapshot();
    let cables = snapshot.connections.into_iter();
    cables.map(|c| (c.from, c.to, c.to_port)).collect()
}

fn cable(from: &str, to: &str, to_port: &str) -> (String, String, String) {
    (from.into(), to.into(), to_port.into())
}

/// The largest sample of `blocks` blocks, once a change's fade has ended.
fn level(pump: &Pump, blocks: usize) -> f32 {
    pump.render(20);
    peak(&pump.left(blocks))
}

/// Cycles started in four seconds, from the second block on.
fn cycles_in_four_seconds(pump: &Pump) -> usize {
    pump.render(1);
    let played = pump.left(4 * RATE as usize / BLOCK);
    let starts = played.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0);
    starts.count()
}

#[test]
fn test_set_nonexistent_module_is_refused() {
    // Writes are resolved before they are queued, so an unknown module is
    // reported at once.
    let (running, _pump) = build_simple_invention();
    let result = running.set_module_input("nonexistent", "frequency", 100.0);
    assert!(matches!(
        result,
        Err(GraphCommandError::UnknownModule(id)) if id == "nonexistent"
    ));
    running.stop();
}

#[test]
fn test_set_nonexistent_port_is_refused() {
    let (running, _pump) = build_simple_invention();
    let result = running.set_module_input("osc", "nonexistent", 100.0);
    assert!(matches!(result, Err(GraphCommandError::InvalidPort(_))));
    running.stop();
}

#[test]
fn the_last_of_many_queued_input_writes_is_the_one_heard() {
    let (running, pump) = build_simple_invention();
    for i in 0..100 {
        let freq = 200.0 + i as f32;
        running
            .set_module_input("osc", "frequency", freq)
            .unwrap_or_else(|e| panic!("write {i}: {e}"));
    }
    assert_eq!(cycles_in_four_seconds(&pump).div_ceil(4), 299);
    running.stop();
}

#[test]
fn the_last_of_many_queued_control_writes_is_read_back_and_heard() {
    let (running, pump) = build_simple_invention();
    for i in 0..100 {
        let freq = ControlValue::Number(200.0 + i as f32);
        running
            .set_control("osc", "frequency", freq)
            .unwrap_or_else(|e| panic!("write {i}: {e}"));
    }
    let cycles = cycles_in_four_seconds(&pump);
    let frequency = running.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(299.0));
    assert_eq!(cycles.div_ceil(4), 299);
    running.stop();
}

// --- Module lifecycle tests ---

#[test]
fn test_add_module_exposes_its_controls() {
    let (running, _pump) = build_simple_invention();
    let config = serde_json::json!({});
    running
        .add_module("clock2", "clock", &config)
        .expect("Failed to add clock module");
    let bpm = running.get_control("clock2", "bpm");
    assert_eq!(bpm.ok(), Some(fugue::ControlValue::Number(120.0)));
    running.stop();
}

#[test]
fn adding_a_module_under_an_id_in_use_replaces_it_where_it_stands() {
    let (running, pump) = build_simple_invention();
    let config = serde_json::json!({"frequency": 220.0});
    running.add_module("osc", "oscillator", &config).unwrap();
    assert_eq!(modules(&running), ["osc", "dac"]);
    assert_eq!(cables(&running), [cable("osc", "dac", "audio")]);
    pump.render(20);
    assert_eq!(cycles_in_four_seconds(&pump).div_ceil(4), 220);
    running.stop();
}

#[test]
fn test_add_module_unknown_type_fails() {
    let (running, _pump) = build_simple_invention();
    let config = serde_json::json!({});
    let result = running.add_module("x", "nonexistent", &config);
    assert!(matches!(result, Err(GraphCommandError::UnknownModuleType(t)) if t == "nonexistent"));
    running.stop();
}

#[test]
fn a_removed_module_takes_its_cables_and_its_sound() {
    let (running, pump) = build_simple_invention();
    assert!(level(&pump, 10) > 0.1, "the oscillator plays");
    running.remove_module("osc").unwrap();
    assert_eq!(modules(&running), ["dac"]);
    assert!(cables(&running).is_empty());
    assert_eq!(level(&pump, 10), 0.0);
    running.stop();
}

#[test]
fn removing_an_unknown_module_changes_nothing() {
    let (running, _pump) = build_simple_invention();
    running.remove_module("does_not_exist").unwrap();
    assert_eq!(modules(&running), ["osc", "dac"]);
    assert_eq!(cables(&running), [cable("osc", "dac", "audio")]);
    running.stop();
}

#[test]
fn test_swap_module_preserves_compatible_connections() {
    let (running, _pump) = build_simple_invention();
    running
        .swap_module("osc", "vca", &serde_json::json!({}), true)
        .expect("Failed to swap oscillator for vca");

    let snapshot = running.full_snapshot();
    let osc = snapshot
        .modules
        .iter()
        .find(|module| module.info.id == "osc")
        .expect("swapped module remains present");
    assert_eq!(osc.info.module_type, "vca");
    assert_eq!(snapshot.connections.len(), 1);
    assert_eq!(snapshot.connections[0].from, "osc");
    assert_eq!(snapshot.connections[0].from_port, "audio");
    running.stop();
}

#[test]
fn test_swap_module_prunes_incompatible_connections() {
    let (running, _pump) = build_simple_invention();
    running
        .swap_module("osc", "lfo", &serde_json::json!({}), true)
        .expect("Failed to swap oscillator for lfo");

    let snapshot = running.full_snapshot();
    let osc = snapshot
        .modules
        .iter()
        .find(|module| module.info.id == "osc")
        .expect("swapped module remains present");
    assert_eq!(osc.info.module_type, "lfo");
    assert!(snapshot.connections.is_empty());
    running.stop();
}

#[test]
fn test_swap_module_invalid_type_keeps_existing_module() {
    let (running, _pump) = build_simple_invention();
    let result = running.swap_module("osc", "not_a_module", &serde_json::json!({}), true);
    assert!(matches!(
        result,
        Err(GraphCommandError::UnknownModuleType(_))
    ));

    let snapshot = running.full_snapshot();
    let osc = snapshot
        .modules
        .iter()
        .find(|module| module.info.id == "osc")
        .expect("original module remains present");
    assert_eq!(osc.info.module_type, "oscillator");
    assert_eq!(snapshot.connections.len(), 1);
    running.stop();
}

#[test]
fn a_swap_told_to_keep_no_connections_leaves_the_module_unpatched() {
    let (running, pump) = build_simple_invention();
    assert!(level(&pump, 10) > 0.1, "the oscillator plays");
    let config = serde_json::json!({"frequency": 220.0});
    running
        .swap_module("osc", "oscillator", &config, false)
        .unwrap();
    assert_eq!(modules(&running), ["osc", "dac"]);
    assert!(cables(&running).is_empty());
    assert_eq!(level(&pump, 10), 0.0);
    let frequency = running.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(220.0));
    running.stop();
}

#[test]
fn swapping_an_unknown_module_is_refused_and_adds_none() {
    let (running, _pump) = build_simple_invention();
    let result = running.swap_module("other", "vca", &serde_json::json!({}), true);
    assert!(matches!(result, Err(GraphCommandError::UnknownModule(id)) if id == "other"));
    assert_eq!(modules(&running), ["osc", "dac"]);
    running.stop();
}

// --- Connection management tests ---

#[test]
fn an_added_module_is_heard_once_connected_and_gone_once_removed() {
    let (running, pump) = build_simple_invention();
    running.remove_module("osc").unwrap();
    let config = serde_json::json!({"frequency": 220.0});
    running.add_module("osc2", "oscillator", &config).unwrap();
    assert_eq!(modules(&running), ["dac", "osc2"]);
    assert_eq!(level(&pump, 10), 0.0, "patched into nothing yet");

    running.connect("osc2", "audio", "dac", "audio").unwrap();
    assert_eq!(cables(&running), [cable("osc2", "dac", "audio")]);
    assert!(level(&pump, 10) > 0.1);

    running.remove_module("osc2").unwrap();
    assert_eq!(modules(&running), ["dac"]);
    assert_eq!(level(&pump, 10), 0.0);
    running.stop();
}

#[test]
fn test_connect_unknown_source_module_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.connect("nonexistent", "audio", "dac", "audio");
    assert!(matches!(result, Err(GraphCommandError::UnknownModule(id)) if id == "nonexistent"));
    running.stop();
}

#[test]
fn test_connect_unknown_dest_module_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.connect("osc", "audio", "nonexistent", "audio");
    assert!(matches!(result, Err(GraphCommandError::UnknownModule(id)) if id == "nonexistent"));
    running.stop();
}

#[test]
fn test_connect_invalid_output_port_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.connect("osc", "bad_port", "dac", "audio");
    assert!(matches!(result, Err(GraphCommandError::InvalidPort(msg)) if msg.contains("bad_port")));
    running.stop();
}

#[test]
fn test_connect_invalid_input_port_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.connect("osc", "audio", "dac", "bad_port");
    assert!(matches!(result, Err(GraphCommandError::InvalidPort(msg)) if msg.contains("bad_port")));
    running.stop();
}

/// A second cable would sum with the first, at twice its level.
#[test]
fn connecting_a_cable_that_is_there_is_refused_and_changes_nothing() {
    let (running, pump) = build_simple_invention();
    let before = level(&pump, 10);
    let error = running.connect("osc", "audio", "dac", "audio").unwrap_err();
    assert!(matches!(error, GraphCommandError::AlreadyConnected(_)));
    let said = "osc.audio is already connected to dac.audio";
    assert_eq!(error.to_string(), said);
    assert_eq!(cables(&running), [cable("osc", "dac", "audio")]);
    assert_eq!(level(&pump, 10), before);

    // Another port of the same module is another cable, and one removed can
    // be made again.
    running
        .connect("osc", "audio", "dac", "audio_left")
        .unwrap();
    running.disconnect("osc", "audio", "dac", "audio").unwrap();
    running.connect("osc", "audio", "dac", "audio").unwrap();
    assert_eq!(cables(&running).len(), 2);
    running.stop();
}

#[test]
fn a_disconnected_module_stays_and_is_silent() {
    let (running, pump) = build_simple_invention();
    assert!(level(&pump, 10) > 0.1, "the oscillator plays");
    running.disconnect("osc", "audio", "dac", "audio").unwrap();
    assert!(cables(&running).is_empty());
    assert_eq!(modules(&running), ["osc", "dac"]);
    assert_eq!(level(&pump, 10), 0.0);
    running.stop();
}

#[test]
fn disconnecting_a_cable_that_is_not_there_changes_nothing() {
    let (running, _pump) = build_simple_invention();
    for (from, to_port) in [("nonexistent", "audio"), ("osc", "audio_left")] {
        running.disconnect(from, "audio", "dac", to_port).unwrap();
    }
    assert_eq!(cables(&running), [cable("osc", "dac", "audio")]);
    running.stop();
}

// --- Cycle safety tests ---

#[test]
fn a_loop_patched_live_plays_on_within_range() {
    let (running, pump) = build_simple_invention();
    let config = serde_json::json!({"frequency": 220.0});
    running.add_module("osc2", "oscillator", &config).unwrap();
    // Each oscillator modulates the other's frequency.
    running
        .connect("osc", "audio", "osc2", "frequency_mod")
        .unwrap();
    running
        .connect("osc2", "audio", "osc", "frequency_mod")
        .unwrap();
    assert_eq!(cables(&running).len(), 3);

    pump.render(20);
    let (left, right) = pump.render(750);
    for sample in left.iter().chain(&right) {
        assert!(sample.is_finite() && sample.abs() <= 1.0, "{sample}");
    }
    let last = &left[left.len() - 4800..];
    assert!(last.iter().any(|s| s.abs() > 0.1), "still playing");
    running.stop();
}

// --- Control value API tests ---

#[test]
fn test_list_controls_succeeds() {
    let (running, _pump) = build_simple_invention();
    let controls = running
        .list_controls("osc")
        .expect("Failed to list controls");
    let keys: Vec<&str> = controls.iter().map(|c| c.key.as_str()).collect();
    assert!(
        keys.contains(&"frequency"),
        "Expected 'frequency' control, got: {:?}",
        keys
    );
    assert!(
        keys.contains(&"waveform"),
        "Expected 'waveform' control, got: {:?}",
        keys
    );
    running.stop();
}

#[test]
fn test_list_controls_unknown_module_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.list_controls("nonexistent");
    assert!(matches!(result, Err(GraphCommandError::UnknownModule(id)) if id == "nonexistent"));
    running.stop();
}

#[test]
fn test_list_all_controls() {
    let (running, _pump) = build_simple_invention();
    let all = running.list_all_controls();
    // The dac has no controls, so it is not listed.
    let ids: Vec<&str> = all.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["osc"]);
    assert!(all[0].1.iter().any(|control| control.key == "frequency"));
    running.stop();
}

#[test]
fn test_get_control_unknown_module_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.get_control("nonexistent", "frequency");
    assert!(matches!(result, Err(GraphCommandError::UnknownModule(id)) if id == "nonexistent"));
    running.stop();
}

#[test]
fn test_get_control_invalid_key_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.get_control("osc", "bad_key");
    assert!(matches!(result, Err(GraphCommandError::ControlError(_))));
    running.stop();
}

#[test]
fn a_written_control_reads_back_once_applied() {
    let (running, pump) = build_simple_invention();
    running
        .set_control("osc", "frequency", ControlValue::Number(880.0))
        .unwrap();
    pump.render(1);
    let frequency = running.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(880.0));
    running.stop();
}

#[test]
fn test_set_control_unknown_module_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.set_control("nonexistent", "frequency", ControlValue::Number(440.0));
    assert!(matches!(result, Err(GraphCommandError::UnknownModule(id)) if id == "nonexistent"));
    running.stop();
}

#[test]
fn test_set_control_invalid_key_fails() {
    let (running, _pump) = build_simple_invention();
    let result = running.set_control("osc", "bad_key", ControlValue::Number(1.0));
    assert!(matches!(result, Err(GraphCommandError::ControlError(_))));
    running.stop();
}

#[test]
fn an_added_module_takes_control_writes() {
    let (running, pump) = build_simple_invention();
    let config = serde_json::json!({"frequency": 440.0});
    running.add_module("osc2", "oscillator", &config).unwrap();
    running
        .set_control("osc2", "frequency", ControlValue::Number(220.0))
        .unwrap();
    pump.render(1);
    let frequency = running.get_control("osc2", "frequency").unwrap();
    assert_eq!(frequency, ControlValue::Number(220.0));
    running.stop();
}
