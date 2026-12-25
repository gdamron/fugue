//! A control the piece narrows, in a running graph: every writer is held
//! within the range, a development instance's controls as a module's own,
//! live and offline alike.

use serde_json::json;

use crate::invention::manual_backend::{Settled, SAMPLE_RATE};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::{ControlValue, ControlWrite, Invention, InventionBuilder, RenderEngine};

const NARROWED: (f32, f32) = (0.25, 0.5);

/// A mixer's level, and a development's: `amount` as it is, `drive` mapped.
const CONTROLS: [(&str, &str); 3] = [("mix", "level.0"), ("kit", "amount"), ("kit", "drive")];

/// A mixer and an instance of a development over one, with what `extra`
/// adds.
fn piece(extra: &[serde_json::Value]) -> Invention {
    let mixer = |id: &str| {
        json!({ "id": id, "type": "mixer",
                "config": { "channel_count": 2, "levels": [0.375, 0.375] } })
    };
    let mut modules = vec![
        mixer("mix"),
        json!({ "id": "kit", "type": "kit", "config": { "drive": 0.375 } }),
        json!({ "id": "dac", "type": "dac" }),
    ];
    modules.extend_from_slice(extra);
    let kit = json!({
        "version": "1.0.0", "modules": [mixer("inner")], "connections": [],
        "outputs": [{ "name": "audio", "from": "inner", "from_port": "audio_left" }],
        "controls": [
            { "name": "amount", "module": "inner", "control": "level.0" },
            { "name": "drive", "module": "inner", "control": "level.1",
              "range": { "min": 0, "max": 1 }, "target_range": { "min": 1, "max": 0 } },
            { "name": "reached", "module": "inner", "control": "level.1" }
        ]
    });
    let document = json!({
        "version": "1.0.0",
        "developments": [{ "name": "kit", "definition": kit }],
        "modules": modules,
        "connections": []
    });
    Invention::from_json(&document.to_string()).unwrap()
}

fn narrow(surfaces: &indexmap::IndexMap<String, ControlSurfaceInstance>) {
    for (module, key) in CONTROLS {
        surfaces[module].narrow(key, Some(NARROWED));
    }
}

fn started(document: Invention) -> Settled {
    let (runtime, _) = InventionBuilder::new(SAMPLE_RATE).build(document).unwrap();
    narrow(&runtime.control_surfaces.lock().unwrap());
    Settled::start(runtime)
}

fn rendered() -> RenderEngine {
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_invention(piece(&[])).unwrap();
    narrow(&engine.snapshot().control_surfaces.lock().unwrap());
    engine
}

fn number(value: f32) -> ControlValue {
    ControlValue::Number(value)
}

#[test]
fn a_front_doors_write_is_held_and_says_so_live_and_offline() {
    let live = started(piece(&[]));
    let offline = rendered();
    for (module, key) in CONTROLS {
        for (written, held) in [(0.9, 0.5), (0.1, 0.25), (0.3, 0.3)] {
            let write = [ControlWrite::new(module, key, number(written))];
            let clamped = written != held;
            let label = format!("{module}.{key} = {written}");
            let ack = live.write_controls(&write).controls.remove(0);
            assert_eq!(
                (ack.requested, ack.clamped),
                (Some(number(held)), clamped),
                "{label}"
            );
            assert_eq!(
                live.get_control(module, key).unwrap(),
                number(held),
                "{label}"
            );
            let ack = offline.write_controls(&write).unwrap().remove(0);
            assert_eq!(
                (ack.value, ack.clamped),
                (Some(number(held)), clamped),
                "{label}"
            );
        }
    }
}

/// A write no front door checks: a script's or an agent's.
#[test]
fn a_write_no_rule_checks_is_held_as_it_applies() {
    let live = started(piece(&[]));
    let offline = rendered();
    for (module, key) in CONTROLS {
        for (written, held) in [(0.9, 0.5), (0.1, 0.25)] {
            live.set_control(module, key, number(written)).unwrap();
            assert_eq!(live.get_control(module, key).unwrap(), number(held));
            offline
                .perform_control(module, key, number(written))
                .unwrap();
            assert_eq!(offline.get_control(module, key).unwrap(), number(held));
        }
    }
    // The mapped control is held in its own units, before it is mapped.
    let kit = &live.control_surfaces.lock().unwrap()["kit"];
    let level = kit.automation("reached").unwrap().current();
    assert_eq!(level, Some(0.75));
}

/// A schedule's ramp past the range climbs to its edge and stays there.
#[test]
fn a_schedule_is_held() {
    for (module, key) in CONTROLS {
        let scheduler = json!({ "id": "sched", "type": "control_scheduler", "config": {
            "schedule": [{ "at_step": 0, "module": module, "control": key,
                           "value": 1.0, "ramp_steps": 2 }]
        } });
        let clock = json!({ "id": "clock", "type": "clock", "config": { "bpm": 1200 } });
        let mut document = piece(&[clock, scheduler]);
        document.connections = serde_json::from_value(json!([
            { "from": "clock", "from_port": "beat", "to": "sched", "to_port": "clock" }
        ]))
        .unwrap();
        let live = started(document);
        let mut last = 0.0;
        for _ in 0..200 {
            let now = live.get_control(module, key).unwrap().as_number().unwrap();
            assert!(
                (NARROWED.0..=NARROWED.1).contains(&now),
                "{module}.{key} at {now}"
            );
            assert!(now >= last, "{module}.{key} fell from {last} to {now}");
            last = now;
        }
        assert_eq!(last, NARROWED.1, "{module}.{key}");
    }
}
